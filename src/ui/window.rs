use crate::cache::CacheManager;
use crate::config::AppConfig;
use crate::model::{
    format_timestamp, Category, ClipResult, DurationFilter, SearchModifiers, SearchQuery, SortOrder,
};
use crate::providers::{aggregate_search, build_http_client, filter_clips};
use crate::ui::card::build_clip_tile;
use crate::ui::dnd::{attach_file_drag_source, copy_file_to_clipboard, sym_icon};
use crate::ui::preview_panel::PreviewPanel;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveView {
    Browse,
    Downloads,
}

struct UiState {
    view: ActiveView,
    category: Category,
    sort: SortOrder,
    direct_only: bool,
    dur_filter: DurationFilter,
    source_filter: Option<String>,
    modifiers: SearchModifiers,
    raw_results: Vec<ClipResult>,
    selected_clip_id: Option<String>,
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
        .default_width(1360)
        .default_height(840)
        .build();

    let http = build_http_client();
    let state = Rc::new(RefCell::new(UiState {
        view: ActiveView::Browse,
        category: Category::Universal,
        sort: SortOrder::Relevance,
        direct_only: false,
        dur_filter: DurationFilter::Any,
        source_filter: None,
        modifiers: SearchModifiers::default(),
        raw_results: vec![],
        selected_clip_id: None,
        search_seq: 0,
    }));

    // ========================================================================
    // Pure Custom macOS Titlebar (WindowHandle — zero GTK HeaderBar chrome)
    // ========================================================================
    let title_handle = gtk4::WindowHandle::new();
    let titlebar = gtk4::CenterBox::new();
    titlebar.add_css_class("macos-titlebar");

    // Left: Traffic lights + Collapsible Sidebar toggle
    let left_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    left_bar.set_valign(gtk4::Align::Center);

    let traffic_group = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
    traffic_group.add_css_class("traffic-group");
    traffic_group.set_valign(gtk4::Align::Center);

    let btn_close = make_traffic("traffic-close");
    let btn_min = make_traffic("traffic-min");
    let btn_max = make_traffic("traffic-max");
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
    traffic_group.append(&btn_close);
    traffic_group.append(&btn_min);
    traffic_group.append(&btn_max);

    let sidebar_toggle = gtk4::ToggleButton::new();
    sidebar_toggle.add_css_class("icon-btn");
    sidebar_toggle.set_active(true);
    sidebar_toggle.set_child(Some(&sym_icon("sidebar-show-symbolic", 15)));
    sidebar_toggle.set_tooltip_text(Some("Toggle Sidebar (Ctrl+\\)"));

    left_bar.append(&traffic_group);
    left_bar.append(&sidebar_toggle);
    titlebar.set_start_widget(Some(&left_bar));

    // Center: Pure macOS Spotlight Search Shell
    let search_shell = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    search_shell.add_css_class("search-shell");
    search_shell.set_valign(gtk4::Align::Center);
    search_shell.set_size_request(360, 30);

    let search_ic = sym_icon("system-search-symbolic", 14);
    search_ic.set_opacity(0.48);
    let search_entry = gtk4::Entry::new();
    search_entry.add_css_class("search-input");
    search_entry.set_hexpand(true);
    search_entry.set_placeholder_text(Some(Category::Universal.placeholder()));
    let status_spinner = gtk4::Spinner::new();
    status_spinner.set_valign(gtk4::Align::Center);
    status_spinner.set_visible(false);

    search_shell.append(&search_ic);
    search_shell.append(&search_entry);
    search_shell.append(&status_spinner);
    titlebar.set_center_widget(Some(&search_shell));

    // Right: Collapsible Inspector Toggle
    let right_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    right_bar.set_valign(gtk4::Align::Center);
    let inspector_toggle = gtk4::ToggleButton::new();
    inspector_toggle.add_css_class("icon-btn");
    inspector_toggle.set_active(true);
    inspector_toggle.set_child(Some(&sym_icon("sidebar-show-right-symbolic", 15)));
    inspector_toggle.set_tooltip_text(Some("Toggle Inspector (Ctrl+I)"));
    right_bar.append(&inspector_toggle);
    titlebar.set_end_widget(Some(&right_bar));

    title_handle.set_child(Some(&titlebar));
    window.set_titlebar(Some(&title_handle));

    // ========================================================================
    // Outer Resizable Paned: Collapsible Sidebar | Workspace
    // ========================================================================
    let outer_paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
    outer_paned.set_shrink_start_child(true);
    outer_paned.set_resize_start_child(false);
    outer_paned.set_shrink_end_child(false);
    outer_paned.set_resize_end_child(true);
    outer_paned.set_position(196);

    // Left Collapsible Sidebar (Pure Apple Minimalism — zero temp cache noise)
    let sidebar_scroll = gtk4::ScrolledWindow::new();
    sidebar_scroll.set_hscrollbar_policy(gtk4::PolicyType::Never);
    sidebar_scroll.set_vexpand(true);
    sidebar_scroll.set_size_request(150, -1);

    let sidebar = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    sidebar.add_css_class("sidebar");

    let mut cat_buttons: Vec<(Category, gtk4::Button)> = Vec::new();
    for &cat in Category::ALL {
        let btn = make_nav_button(cat.label());
        if cat == Category::Universal {
            btn.add_css_class("active");
        }
        sidebar.append(&btn);
        cat_buttons.push((cat, btn));
    }

    let side_sep = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    side_sep.add_css_class("hairline");
    side_sep.set_margin_top(10);
    side_sep.set_margin_bottom(6);
    sidebar.append(&side_sep);

    // Clean Downloads / Library View Button
    let downloads_btn = gtk4::Button::new();
    downloads_btn.add_css_class("nav-item");
    let dl_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    dl_row.append(&sym_icon("folder-download-symbolic", 14));
    let dl_lbl = gtk4::Label::new(Some("Downloads"));
    dl_lbl.set_hexpand(true);
    dl_lbl.set_xalign(0.0);
    let dl_count_lbl = gtk4::Label::new(None);
    dl_count_lbl.add_css_class("nav-count");
    dl_row.append(&dl_lbl);
    dl_row.append(&dl_count_lbl);
    downloads_btn.set_child(Some(&dl_row));
    sidebar.append(&downloads_btn);

    // Dynamic Sources List (hidden until a search populates it)
    let sources_caption = gtk4::Label::new(Some("Sources"));
    sources_caption.add_css_class("section-caption");
    sources_caption.set_xalign(0.0);
    sources_caption.set_visible(false);
    sidebar.append(&sources_caption);

    let provider_stats_box = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    sidebar.append(&provider_stats_box);

    sidebar_scroll.set_child(Some(&sidebar));
    outer_paned.set_start_child(Some(&sidebar_scroll));

    // ========================================================================
    // Inner Resizable Paned: Center Browser | Right Inspector
    // ========================================================================
    let inner_paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
    inner_paned.set_shrink_start_child(false);
    inner_paned.set_resize_start_child(true);
    inner_paned.set_shrink_end_child(true);
    inner_paned.set_resize_end_child(false);
    inner_paned.set_position(760);

    // Center Stack: Browse Grid vs Downloads Library
    let center_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    center_vbox.set_hexpand(true);
    center_vbox.set_vexpand(true);

    // Single-Line macOS Sub-Toolbar: Segmented Control + Filters Popover + Sort Popover
    let toolbar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    toolbar.add_css_class("toolbar-strip");

    // macOS Segmented Control: All | Twixtor | Raw | Scenepack
    let seg_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
    seg_box.add_css_class("segmented");
    let seg_all = make_seg("All", true);
    let seg_twixtor = make_seg("Twixtor", false);
    let seg_raw = make_seg("Raw", false);
    let seg_pack = make_seg("Scenepack", false);
    seg_twixtor.set_group(Some(&seg_all));
    seg_raw.set_group(Some(&seg_all));
    seg_pack.set_group(Some(&seg_all));
    seg_box.append(&seg_all);
    seg_box.append(&seg_twixtor);
    seg_box.append(&seg_raw);
    seg_box.append(&seg_pack);
    toolbar.append(&seg_box);

    let tb_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    tb_spacer.set_hexpand(true);
    toolbar.append(&tb_spacer);

    // Compact macOS Filters Popover Button
    let filter_mb = gtk4::MenuButton::new();
    filter_mb.add_css_class("subtle-btn");
    let filter_btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    filter_btn_box.append(&sym_icon("preferences-other-symbolic", 13));
    let filter_btn_lbl = gtk4::Label::new(Some("Filters"));
    filter_btn_box.append(&filter_btn_lbl);
    filter_mb.set_child(Some(&filter_btn_box));

    let filter_pop = gtk4::Popover::new();
    filter_pop.add_css_class("filter-popover");
    let pop_body = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    pop_body.set_size_request(230, -1);

    // Quality checkboxes inside Popover
    let lbl_q = gtk4::Label::new(Some("Quality & Format"));
    lbl_q.add_css_class("pop-label");
    lbl_q.set_xalign(0.0);
    pop_body.append(&lbl_q);

    let chk_4k = make_pop_check("4K only");
    let chk_1080 = make_pop_check("1080p or higher");
    let chk_60 = make_pop_check("60fps+");
    let chk_vert = make_pop_check("Vertical (9:16)");
    let chk_wide = make_pop_check("Widescreen (16:9)");
    pop_body.append(&chk_4k);
    pop_body.append(&chk_1080);
    pop_body.append(&chk_60);
    pop_body.append(&chk_vert);
    pop_body.append(&chk_wide);

    let lbl_s = gtk4::Label::new(Some("Clip Options"));
    lbl_s.add_css_class("pop-label");
    lbl_s.set_xalign(0.0);
    pop_body.append(&lbl_s);

    let chk_sakuga = make_pop_check("Sakuga");
    let chk_nosubs = make_pop_check("No subtitles");
    let chk_stream = make_pop_check("Streamable only");
    pop_body.append(&chk_sakuga);
    pop_body.append(&chk_nosubs);
    pop_body.append(&chk_stream);

    // Length segmented mini-buttons inside Popover
    let lbl_d = gtk4::Label::new(Some("Length"));
    lbl_d.add_css_class("pop-label");
    lbl_d.set_xalign(0.0);
    pop_body.append(&lbl_d);

    let dur_grid = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
    dur_grid.add_css_class("segmented");
    let dur_any = make_seg("Any", true);
    let dur_short = make_seg("<30s", false);
    let dur_med = make_seg("3m", false);
    let dur_pack = make_seg("3m+", false);
    dur_short.set_group(Some(&dur_any));
    dur_med.set_group(Some(&dur_any));
    dur_pack.set_group(Some(&dur_any));
    dur_grid.append(&dur_any);
    dur_grid.append(&dur_short);
    dur_grid.append(&dur_med);
    dur_grid.append(&dur_pack);
    pop_body.append(&dur_grid);

    let reset_btn = gtk4::Button::with_label("Reset Filters");
    reset_btn.add_css_class("secondary-action");
    reset_btn.set_margin_top(6);
    pop_body.append(&reset_btn);

    filter_pop.set_child(Some(&pop_body));
    filter_mb.set_popover(Some(&filter_pop));
    toolbar.append(&filter_mb);

    // Compact macOS Sort Popover MenuButton (zero GTK DropDown!)
    let sort_mb = gtk4::MenuButton::new();
    sort_mb.add_css_class("subtle-btn");
    let sort_btn_lbl = gtk4::Label::new(Some("Relevance"));
    let sort_btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    sort_btn_box.append(&sort_btn_lbl);
    sort_btn_box.append(&sym_icon("pan-down-symbolic", 12));
    sort_mb.set_child(Some(&sort_btn_box));

    let sort_pop = gtk4::Popover::new();
    sort_pop.add_css_class("filter-popover");
    let sort_list = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    sort_pop.set_child(Some(&sort_list));
    sort_mb.set_popover(Some(&sort_pop));
    toolbar.append(&sort_mb);

    center_vbox.append(&toolbar);

    // Main Content Stack (Browse FlowBox vs Downloads List)
    let center_stack = gtk4::Stack::new();
    center_stack.set_vexpand(true);
    center_stack.set_hexpand(true);

    // Browse Scroller + Responsive Borderless Tile Grid
    let browse_scroll = gtk4::ScrolledWindow::new();
    browse_scroll.set_vexpand(true);
    browse_scroll.set_hexpand(true);

    let flow = gtk4::FlowBox::new();
    flow.set_valign(gtk4::Align::Start);
    flow.set_selection_mode(gtk4::SelectionMode::None);
    flow.set_column_spacing(14);
    flow.set_row_spacing(18);
    flow.set_margin_start(16);
    flow.set_margin_end(16);
    flow.set_margin_top(16);
    flow.set_margin_bottom(16);
    flow.set_min_children_per_line(1);
    flow.set_max_children_per_line(5);
    flow.set_homogeneous(true);

    // Pure Empty Initial State
    let empty_browse = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    empty_browse.set_valign(gtk4::Align::Center);
    empty_browse.set_halign(gtk4::Align::Center);
    empty_browse.set_vexpand(true);
    let eb_ic = sym_icon("system-search-symbolic", 28);
    eb_ic.add_css_class("empty-icon");
    let eb_lbl = gtk4::Label::new(Some("Search clips"));
    eb_lbl.add_css_class("empty-label");
    empty_browse.append(&eb_ic);
    empty_browse.append(&eb_lbl);

    let browse_stack = gtk4::Stack::new();
    browse_scroll.set_child(Some(&flow));
    browse_stack.add_named(&empty_browse, Some("empty"));
    browse_stack.add_named(&browse_scroll, Some("grid"));
    browse_stack.set_visible_child_name("empty");

    // Downloads / Saved Clips View
    let dl_scroll = gtk4::ScrolledWindow::new();
    dl_scroll.set_vexpand(true);
    dl_scroll.set_hexpand(true);
    let dl_list_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    dl_list_box.set_margin_start(16);
    dl_list_box.set_margin_end(16);
    dl_list_box.set_margin_top(16);
    dl_list_box.set_margin_bottom(16);
    dl_scroll.set_child(Some(&dl_list_box));

    center_stack.add_named(&browse_stack, Some("browse"));
    center_stack.add_named(&dl_scroll, Some("downloads"));
    center_stack.set_visible_child_name("browse");
    center_vbox.append(&center_stack);

    inner_paned.set_start_child(Some(&center_vbox));

    // ========================================================================
    // Downloads Refresh Closure + Right Inspector
    // ========================================================================
    let preview_slot: Rc<RefCell<Option<PreviewPanel>>> = Rc::new(RefCell::new(None));
    let refresh_downloads: Rc<dyn Fn()> = {
        let box_c = dl_list_box.clone();
        let cache_c = cache.clone();
        let count_c = dl_count_lbl.clone();
        let ps = preview_slot.clone();
        Rc::new(move || {
            populate_downloads_view(&box_c, &cache_c, &count_c, ps.clone());
        })
    };

    let preview = PreviewPanel::new(
        window.clone(),
        rt.clone(),
        cache.clone(),
        config.preview_max_height,
        refresh_downloads.clone(),
    );
    *preview_slot.borrow_mut() = Some(preview.clone());
    preview.root.set_size_request(280, -1);
    inner_paned.set_end_child(Some(&preview.root));

    outer_paned.set_end_child(Some(&inner_paned));
    window.set_child(Some(&outer_paned));

    refresh_downloads();

    // ========================================================================
    // Collapsible Sidebar & Inspector Toggles (remember last divider width!)
    // ========================================================================
    {
        let sb = sidebar_scroll.clone();
        let op = outer_paned.clone();
        let last_pos = Rc::new(RefCell::new(196i32));
        sidebar_toggle.connect_toggled(move |btn| {
            if btn.is_active() {
                sb.set_visible(true);
                op.set_position((*last_pos.borrow()).max(160));
            } else {
                let p = op.position();
                if p > 80 {
                    *last_pos.borrow_mut() = p;
                }
                sb.set_visible(false);
            }
        });
    }
    {
        let insp = preview.root.clone();
        let ip = inner_paned.clone();
        let last_width = Rc::new(RefCell::new(400i32));
        inspector_toggle.connect_toggled(move |btn| {
            if btn.is_active() {
                insp.set_visible(true);
                let total = ip.width().max(800);
                ip.set_position((total - *last_width.borrow()).max(320));
            } else {
                let total = ip.width();
                let w = total - ip.position();
                if w > 180 {
                    *last_width.borrow_mut() = w;
                }
                insp.set_visible(false);
            }
        });
    }

    // ========================================================================
    // Render Filtered Results Grid
    // ========================================================================
    let update_filter_indicator = {
        let st = state.clone();
        let mb = filter_mb.clone();
        let lbl = filter_btn_lbl.clone();
        Rc::new(move || {
            let s = st.borrow();
            let mut n = 0usize;
            if s.modifiers.four_k { n += 1; }
            if s.modifiers.hd_1080p { n += 1; }
            if s.modifiers.sixty_fps { n += 1; }
            if s.modifiers.vertical { n += 1; }
            if s.modifiers.widescreen { n += 1; }
            if s.modifiers.sakuga { n += 1; }
            if s.modifiers.no_subs { n += 1; }
            if s.direct_only { n += 1; }
            if s.dur_filter != DurationFilter::Any { n += 1; }
            if n > 0 {
                mb.add_css_class("has-active");
                lbl.set_text(&format!("Filters ({n})"));
            } else {
                mb.remove_css_class("has-active");
                lbl.set_text("Filters");
            }
        })
    };

    let render_grid: Rc<dyn Fn()> = {
        let st = state.clone();
        let flow_c = flow.clone();
        let bstack = browse_stack.clone();
        let eb_l = eb_lbl.clone();
        let http_c = http.clone();
        let rt_c = rt.clone();
        let preview_c = preview.clone();
        let insp_toggle = inspector_toggle.clone();
        let ufi = update_filter_indicator.clone();

        Rc::new(move || {
            ufi();
            while let Some(child) = flow_c.first_child() {
                flow_c.remove(&child);
            }
            let (filtered, total, cat, sel_id) = {
                let s = st.borrow();
                let f = filter_clips(
                    &s.raw_results,
                    &s.modifiers,
                    s.direct_only,
                    s.source_filter.as_deref(),
                    s.dur_filter,
                    s.sort,
                );
                (f, s.raw_results.len(), s.category, s.selected_clip_id.clone())
            };

            if filtered.is_empty() {
                eb_l.set_text(if total == 0 {
                    "Search clips"
                } else {
                    "No matching clips"
                });
                bstack.set_visible_child_name("empty");
                return;
            }

            bstack.set_visible_child_name("grid");

            let active_tile: Rc<RefCell<Option<gtk4::Box>>> = Rc::new(RefCell::new(None));
            let on_sel = Rc::new({
                let p = preview_c.clone();
                let st_s = st.clone();
                let at = active_tile.clone();
                let it = insp_toggle.clone();
                move |clip: ClipResult, tile: gtk4::Box| {
                    if let Some(prev) = at.borrow().as_ref() {
                        prev.remove_css_class("selected");
                    }
                    tile.add_css_class("selected");
                    *at.borrow_mut() = Some(tile);
                    st_s.borrow_mut().selected_clip_id = Some(clip.id.clone());
                    if !it.is_active() {
                        it.set_active(true);
                    }
                    p.load_clip(clip, cat);
                }
            });

            for clip in filtered {
                let is_sel = sel_id.as_deref() == Some(clip.id.as_str());
                let tile = build_clip_tile(clip, is_sel, http_c.clone(), rt_c.clone(), on_sel.clone());
                if is_sel {
                    *active_tile.borrow_mut() = Some(tile.clone());
                }
                flow_c.append(&tile);
            }
        })
    };

    // Populate Sort Popover
    for &ord in SortOrder::ALL {
        let b = gtk4::Button::with_label(ord.label());
        b.add_css_class("pop-row");
        if let Some(l) = b.child().and_downcast::<gtk4::Label>() {
            l.set_xalign(0.0);
        }
        let st_c = state.clone();
        let lbl_c = sort_btn_lbl.clone();
        let pop_c = sort_pop.clone();
        let rd_c = render_grid.clone();
        b.connect_clicked(move |_| {
            st_c.borrow_mut().sort = ord;
            lbl_c.set_text(ord.label());
            pop_c.popdown();
            rd_c();
        });
        sort_list.append(&b);
    }

    // ========================================================================
    // Async Multi-Provider Search
    // ========================================================================
    let all_cat_btns = Rc::new(cat_buttons);
    let trigger_search: Rc<dyn Fn()> = {
        let st = state.clone();
        let entry = search_entry.clone();
        let http_c = http.clone();
        let rt_c = rt.clone();
        let cfg_c = config.clone();
        let cache_c = cache.clone();
        let spin = status_spinner.clone();
        let stats_box = provider_stats_box.clone();
        let src_cap = sources_caption.clone();
        let render = render_grid.clone();
        let cstack = center_stack.clone();
        let tb = toolbar.clone();
        let dl_b = downloads_btn.clone();
        let cats = all_cat_btns.clone();

        Rc::new(move || {
            let text = entry.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            // Switch back to Browse view if user searched from Downloads
            {
                let mut s = st.borrow_mut();
                s.view = ActiveView::Browse;
                let active_cat = s.category;
                dl_b.remove_css_class("active");
                for (c, b) in cats.iter() {
                    if *c == active_cat {
                        b.add_css_class("active");
                    } else {
                        b.remove_css_class("active");
                    }
                }
            }
            cstack.set_visible_child_name("browse");
            tb.set_visible(true);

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
            spin.set_visible(true);
            spin.start();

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
            let cap_done = src_cap.clone();
            let render_done = render.clone();
            glib::MainContext::default().spawn_local(async move {
                let Ok(outcome) = rx.await else { return };
                if st_done.borrow().search_seq != seq {
                    return;
                }
                spin_done.stop();
                spin_done.set_visible(false);

                while let Some(ch) = stats_done.first_child() {
                    stats_done.remove(&ch);
                }
                cap_done.set_visible(!outcome.provider_stats.is_empty());

                for (name, n) in &outcome.provider_stats {
                    let btn = gtk4::Button::new();
                    btn.add_css_class("nav-item");
                    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
                    let l1 = gtk4::Label::new(Some(name));
                    l1.set_hexpand(true);
                    l1.set_xalign(0.0);
                    let l2 = gtk4::Label::new(Some(&n.to_string()));
                    l2.add_css_class("nav-count");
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

                        let mut ch = sb_ref.first_child();
                        while let Some(w) = ch {
                            w.remove_css_class("active");
                            ch = w.next_sibling();
                        }
                        if !toggling_off {
                            clicked.add_css_class("active");
                        }
                        render_f();
                    });
                    stats_done.append(&btn);
                }

                st_done.borrow_mut().raw_results = outcome.results;
                render_done();
            });
        })
    };

    // Wire Search Entry
    {
        let ts = trigger_search.clone();
        search_entry.connect_activate(move |_| ts());
    }

    // Wire Category Sidebar Buttons
    for (cat, btn) in all_cat_btns.iter() {
        let cat_val = *cat;
        let btns_ref = all_cat_btns.clone();
        let dl_b = downloads_btn.clone();
        let st = state.clone();
        let entry = search_entry.clone();
        let ts = trigger_search.clone();
        let cstack = center_stack.clone();
        let tb = toolbar.clone();
        btn.connect_clicked(move |_| {
            dl_b.remove_css_class("active");
            for (c, b) in btns_ref.iter() {
                if *c == cat_val {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            {
                let mut s = st.borrow_mut();
                s.view = ActiveView::Browse;
                s.category = cat_val;
            }
            cstack.set_visible_child_name("browse");
            tb.set_visible(true);
            entry.set_placeholder_text(Some(cat_val.placeholder()));
            if !entry.text().trim().is_empty() {
                ts();
            }
        });
    }

    // Wire Downloads Sidebar Button
    {
        let btns_ref = all_cat_btns.clone();
        let st = state.clone();
        let cstack = center_stack.clone();
        let tb = toolbar.clone();
        let rf = refresh_downloads.clone();
        downloads_btn.connect_clicked(move |b| {
            for (_, cb) in btns_ref.iter() {
                cb.remove_css_class("active");
            }
            b.add_css_class("active");
            st.borrow_mut().view = ActiveView::Downloads;
            tb.set_visible(false);
            rf();
            cstack.set_visible_child_name("downloads");
        });
    }

    // Wire Segmented Control (All | Twixtor | Raw | Scenepack)
    wire_segment(&seg_all, &state, &render_grid, &trigger_search, |m| {
        m.twixtor = false;
        m.raw_logoless = false;
        m.scenepack = false;
    }, false);
    wire_segment(&seg_twixtor, &state, &render_grid, &trigger_search, |m| {
        m.twixtor = true;
        m.raw_logoless = false;
        m.scenepack = false;
    }, true);
    wire_segment(&seg_raw, &state, &render_grid, &trigger_search, |m| {
        m.twixtor = false;
        m.raw_logoless = true;
        m.scenepack = false;
    }, true);
    wire_segment(&seg_pack, &state, &render_grid, &trigger_search, |m| {
        m.twixtor = false;
        m.raw_logoless = false;
        m.scenepack = true;
    }, true);

    // Wire Popover Checkboxes & Length Segments
    wire_check(&chk_4k, &state, &render_grid, |s, v| s.modifiers.four_k = v);
    wire_check(&chk_1080, &state, &render_grid, |s, v| s.modifiers.hd_1080p = v);
    wire_check(&chk_60, &state, &render_grid, |s, v| s.modifiers.sixty_fps = v);
    wire_check(&chk_vert, &state, &render_grid, |s, v| s.modifiers.vertical = v);
    wire_check(&chk_wide, &state, &render_grid, |s, v| s.modifiers.widescreen = v);
    wire_check(&chk_sakuga, &state, &render_grid, |s, v| s.modifiers.sakuga = v);
    wire_check(&chk_nosubs, &state, &render_grid, |s, v| s.modifiers.no_subs = v);
    wire_check(&chk_stream, &state, &render_grid, |s, v| s.direct_only = v);

    wire_dur_seg(&dur_any, DurationFilter::Any, &state, &render_grid);
    wire_dur_seg(&dur_short, DurationFilter::ShortUnder30s, &state, &render_grid);
    wire_dur_seg(&dur_med, DurationFilter::Medium30sTo3m, &state, &render_grid);
    wire_dur_seg(&dur_pack, DurationFilter::PackOver3m, &state, &render_grid);

    // Reset Filters
    {
        let st = state.clone();
        let rd = render_grid.clone();
        let pop = filter_pop.clone();
        let chks = vec![
            chk_4k.clone(),
            chk_1080.clone(),
            chk_60.clone(),
            chk_vert.clone(),
            chk_wide.clone(),
            chk_sakuga.clone(),
            chk_nosubs.clone(),
            chk_stream.clone(),
        ];
        let sa = seg_all.clone();
        let da = dur_any.clone();
        reset_btn.connect_clicked(move |_| {
            {
                let mut s = st.borrow_mut();
                s.modifiers = SearchModifiers::default();
                s.direct_only = false;
                s.dur_filter = DurationFilter::Any;
                s.source_filter = None;
            }
            for c in &chks {
                c.set_active(false);
            }
            sa.set_active(true);
            da.set_active(true);
            pop.popdown();
            rd();
        });
    }

    // Keyboard Shortcuts: Ctrl+K Search, Ctrl+\ Sidebar, Ctrl+I Inspector
    let key_ctrl = gtk4::EventControllerKey::new();
    {
        let entry = search_entry.clone();
        let sbt = sidebar_toggle.clone();
        let it = inspector_toggle.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                match key {
                    gdk::Key::k => {
                        entry.grab_focus();
                        entry.select_region(0, -1);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::backslash => {
                        sbt.set_active(!sbt.is_active());
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::i => {
                        it.set_active(!it.is_active());
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(key_ctrl);

    window
}

fn make_traffic(class: &str) -> gtk4::Button {
    let b = gtk4::Button::new();
    b.add_css_class("traffic");
    b.add_css_class(class);
    b
}

fn make_nav_button(label: &str) -> gtk4::Button {
    let b = gtk4::Button::with_label(label);
    b.add_css_class("nav-item");
    if let Some(l) = b.child().and_downcast::<gtk4::Label>() {
        l.set_xalign(0.0);
    }
    b
}

fn make_seg(label: &str, active: bool) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::with_label(label);
    b.add_css_class("seg-btn");
    b.set_active(active);
    b
}

fn make_pop_check(label: &str) -> gtk4::CheckButton {
    let c = gtk4::CheckButton::with_label(label);
    c.add_css_class("pop-check");
    c
}

fn wire_segment<F>(
    btn: &gtk4::ToggleButton,
    state: &Rc<RefCell<UiState>>,
    render: &Rc<dyn Fn()>,
    trigger: &Rc<dyn Fn()>,
    mutate: F,
    refetch: bool,
) where
    F: Fn(&mut SearchModifiers) + 'static,
{
    let st = state.clone();
    let rd = render.clone();
    let ts = trigger.clone();
    btn.connect_toggled(move |b| {
        if !b.is_active() {
            return;
        }
        let has_results = {
            let mut s = st.borrow_mut();
            mutate(&mut s.modifiers);
            !s.raw_results.is_empty()
        };
        if has_results {
            rd();
            if refetch {
                ts();
            }
        }
    });
}

fn wire_check<F>(
    chk: &gtk4::CheckButton,
    state: &Rc<RefCell<UiState>>,
    render: &Rc<dyn Fn()>,
    setter: F,
) where
    F: Fn(&mut UiState, bool) + 'static,
{
    let st = state.clone();
    let rd = render.clone();
    chk.connect_toggled(move |c| {
        setter(&mut st.borrow_mut(), c.is_active());
        rd();
    });
}

fn wire_dur_seg(
    btn: &gtk4::ToggleButton,
    df: DurationFilter,
    state: &Rc<RefCell<UiState>>,
    render: &Rc<dyn Fn()>,
) {
    let st = state.clone();
    let rd = render.clone();
    btn.connect_toggled(move |b| {
        if b.is_active() {
            st.borrow_mut().dur_filter = df;
            rd();
        }
    });
}

fn populate_downloads_view(
    list_box: &gtk4::Box,
    cache: &Arc<CacheManager>,
    count_lbl: &gtk4::Label,
    preview_slot: Rc<RefCell<Option<PreviewPanel>>>,
) {
    while let Some(ch) = list_box.first_child() {
        list_box.remove(&ch);
    }

    let clips = cache.list_clips();
    if clips.is_empty() {
        count_lbl.set_text("");
        let empty = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        empty.set_valign(gtk4::Align::Center);
        empty.set_halign(gtk4::Align::Center);
        empty.set_vexpand(true);
        empty.set_margin_top(120);
        let ic = sym_icon("folder-download-symbolic", 28);
        ic.add_css_class("empty-icon");
        let lbl = gtk4::Label::new(Some("No Downloads"));
        lbl.add_css_class("empty-label");
        empty.append(&ic);
        empty.append(&lbl);
        list_box.append(&empty);
        return;
    }

    count_lbl.set_text(&clips.len().to_string());

    for clip in clips {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        row.add_css_class("drag-file-row");

        // Clean Drag Zone (whole left side is drag-enabled with zero child buttons)
        let drag_zone = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        drag_zone.set_hexpand(true);
        drag_zone.set_cursor_from_name(Some("grab"));
        drag_zone.set_tooltip_text(Some("Drag file into editor"));
        drag_zone.append(&sym_icon("list-drag-handle-symbolic", 14));

        let text_col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        text_col.set_hexpand(true);
        let t = gtk4::Label::new(Some(&clip.title));
        t.add_css_class("tile-title");
        t.set_margin_top(0);
        t.set_xalign(0.0);
        t.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        let dur = (clip.end_secs - clip.start_secs).max(0.0);
        let sub = gtk4::Label::new(Some(&format!(
            "{} · {} ({:.1}s) · {:.1} MB",
            clip.source_name,
            format_timestamp(clip.start_secs),
            dur,
            clip.size_bytes as f64 / 1_048_576.0
        )));
        sub.add_css_class("tile-sub");
        sub.set_xalign(0.0);
        text_col.append(&t);
        text_col.append(&sub);
        drag_zone.append(&text_col);

        attach_file_drag_source(&drag_zone, clip.file_path.clone());
        row.append(&drag_zone);

        // Play
        let play_b = gtk4::Button::new();
        play_b.add_css_class("icon-btn");
        play_b.set_child(Some(&sym_icon("media-playback-start-symbolic", 14)));
        play_b.set_tooltip_text(Some("Preview"));
        {
            let ps = preview_slot.clone();
            let c_clone = clip.clone();
            play_b.connect_clicked(move |_| {
                if let Some(p) = ps.borrow().as_ref() {
                    p.play_local_file(&c_clone);
                }
            });
        }
        row.append(&play_b);

        // Copy file
        let copy_b = gtk4::Button::new();
        copy_b.add_css_class("icon-btn");
        copy_b.set_child(Some(&sym_icon("edit-copy-symbolic", 14)));
        copy_b.set_tooltip_text(Some("Copy File"));
        {
            let p = clip.file_path.clone();
            copy_b.connect_clicked(move |btn| {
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
        row.append(&copy_b);

        // Show in folder
        let rev_b = gtk4::Button::new();
        rev_b.add_css_class("icon-btn");
        rev_b.set_child(Some(&sym_icon("folder-open-symbolic", 14)));
        rev_b.set_tooltip_text(Some("Show in Files"));
        {
            let parent = clip
                .file_path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| clip.file_path.clone());
            rev_b.connect_clicked(move |_| {
                let _ = std::process::Command::new("xdg-open").arg(&parent).spawn();
            });
        }
        row.append(&rev_b);

        // Pin / Favorite
        let pin_b = gtk4::Button::new();
        pin_b.add_css_class("icon-btn");
        pin_b.set_child(Some(&sym_icon(
            if clip.pinned {
                "starred-symbolic"
            } else {
                "non-starred-symbolic"
            },
            14,
        )));
        pin_b.set_tooltip_text(Some(if clip.pinned { "Unpin" } else { "Keep" }));
        {
            let id = clip.id.clone();
            let cache_p = cache.clone();
            let lb = list_box.clone();
            let cl = count_lbl.clone();
            let ps = preview_slot.clone();
            pin_b.connect_clicked(move |_| {
                if cache_p.toggle_pin(&id).is_ok() {
                    populate_downloads_view(&lb, &cache_p, &cl, ps.clone());
                }
            });
        }
        row.append(&pin_b);

        // Delete
        let del_b = gtk4::Button::new();
        del_b.add_css_class("icon-btn");
        del_b.set_child(Some(&sym_icon("edit-delete-symbolic", 14)));
        del_b.set_tooltip_text(Some("Remove"));
        {
            let id = clip.id.clone();
            let cache_d = cache.clone();
            let lb = list_box.clone();
            let cl = count_lbl.clone();
            let ps = preview_slot.clone();
            del_b.connect_clicked(move |_| {
                let _ = cache_d.delete_clip(&id);
                populate_downloads_view(&lb, &cache_d, &cl, ps.clone());
            });
        }
        row.append(&del_b);

        list_box.append(&row);
    }
}
