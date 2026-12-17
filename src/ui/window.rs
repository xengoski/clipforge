use crate::cache::CacheManager;
use crate::config::AppConfig;
use crate::media::trimmer::clipforge_downloads_dir;
use crate::model::{Category, ClipResult, DurationFilter, SearchModifiers, SearchQuery, SortOrder};
use crate::providers::{aggregate_search, build_http_client, filter_clips};
use crate::ui::card::build_clip_tile;
use crate::ui::dnd::{attach_file_drag_source, copy_file_to_clipboard, sym_icon};
use crate::ui::preview_panel::PreviewPanel;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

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
    tile_width: i32,
    sidebar_collapsed: bool,
    search_seq: u64,
}

struct SidebarRowWidgets {
    label: gtk4::Label,
    inner: gtk4::Box,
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
        .default_width(1380)
        .default_height(840)
        .build();
    window.add_css_class("clipforge-root");

    // Hide GNOME's built-in titlebar so our full-height macOS Finder sidebar starts at y=0
    let hidden_tb = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    hidden_tb.set_visible(false);
    window.set_titlebar(Some(&hidden_tb));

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
        tile_width: 224,
        sidebar_collapsed: false,
        search_seq: 0,
    }));

    // ========================================================================
    // Outer Resizable Paned: Full-Height Finder Sidebar | Main Content + Inspector
    // ========================================================================
    let outer_paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
    outer_paned.set_shrink_start_child(false);
    outer_paned.set_resize_start_child(false);
    outer_paned.set_shrink_end_child(false);
    outer_paned.set_resize_end_child(true);
    outer_paned.set_position(212);

    // ========================================================================
    // Full-Height macOS Finder Sidebar (Traffic lights at top-left, 52px collapsed icon rail!)
    // ========================================================================
    let sidebar_pane = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    sidebar_pane.add_css_class("sidebar-pane");
    sidebar_pane.set_size_request(52, -1);

    // Top-left macOS traffic lights inside a WindowHandle so top of sidebar drags the window!
    let traffic_handle = gtk4::WindowHandle::new();
    let traffic_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    traffic_bar.add_css_class("traffic-bar");
    traffic_bar.set_valign(gtk4::Align::Center);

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
    traffic_bar.append(&btn_close);
    traffic_bar.append(&btn_min);
    traffic_bar.append(&btn_max);

    let tl_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    tl_spacer.set_hexpand(true);
    traffic_bar.append(&tl_spacer);

    traffic_handle.set_child(Some(&traffic_bar));
    sidebar_pane.append(&traffic_handle);

    let sidebar_scroll = gtk4::ScrolledWindow::new();
    sidebar_scroll.set_hscrollbar_policy(gtk4::PolicyType::Never);
    sidebar_scroll.set_vexpand(true);

    let sidebar_list = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    sidebar_list.add_css_class("sidebar-list");

    let fav_caption = gtk4::Label::new(Some("Browse"));
    fav_caption.add_css_class("sidebar-section");
    fav_caption.set_xalign(0.0);
    sidebar_list.append(&fav_caption);

    let mut collapsible_rows: Vec<SidebarRowWidgets> = Vec::new();
    let mut cat_buttons: Vec<(Category, gtk4::Button)> = Vec::new();
    for &cat in Category::ALL {
        let (btn, rw) = make_sidebar_nav(category_icon(cat), cat.label());
        if cat == Category::Universal {
            btn.add_css_class("active");
        }
        sidebar_list.append(&btn);
        collapsible_rows.push(rw);
        cat_buttons.push((cat, btn));
    }

    let loc_caption = gtk4::Label::new(Some("Device"));
    loc_caption.add_css_class("sidebar-section");
    loc_caption.set_xalign(0.0);
    sidebar_list.append(&loc_caption);

    // Real ~/Downloads folder view!
    let (downloads_btn, dl_rw) = make_sidebar_nav("folder-download-symbolic", "Downloads");
    let dl_count_lbl = gtk4::Label::new(None);
    dl_count_lbl.add_css_class("side-count");
    dl_rw.inner.append(&dl_count_lbl);
    sidebar_list.append(&downloads_btn);
    collapsible_rows.push(dl_rw);

    // Sources section (visible when expanded & search has hits)
    let sources_caption = gtk4::Label::new(Some("Sources"));
    sources_caption.add_css_class("sidebar-section");
    sources_caption.set_xalign(0.0);
    sources_caption.set_visible(false);
    sidebar_list.append(&sources_caption);

    let provider_stats_box = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    sidebar_list.append(&provider_stats_box);

    sidebar_scroll.set_child(Some(&sidebar_list));
    sidebar_pane.append(&sidebar_scroll);
    outer_paned.set_start_child(Some(&sidebar_pane));

    // ========================================================================
    // Right Side: Finder Unified Toolbar + Inner Resizable Paned + Bottom Status Bar
    // ========================================================================
    let right_root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    right_root.add_css_class("content-root");
    right_root.set_hexpand(true);
    right_root.set_vexpand(true);

    // Unified macOS Finder Floating Toolbar (draggable via WindowHandle!)
    let tb_handle = gtk4::WindowHandle::new();
    let finder_tb = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    finder_tb.add_css_class("finder-toolbar");

    // Sidebar Rail Collapse Toggle (collapses to 52px icon rail, never fully hides!)
    let sidebar_toggle = gtk4::ToggleButton::new();
    sidebar_toggle.add_css_class("pill-icon-btn");
    sidebar_toggle.set_active(true);
    sidebar_toggle.set_child(Some(&sym_icon("sidebar-show-symbolic", 14)));
    sidebar_toggle.set_tooltip_text(Some("Toggle Sidebar (Ctrl+\\)"));

    let view_title = gtk4::Label::new(Some("All"));
    view_title.add_css_class("view-title");
    view_title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    view_title.set_max_width_chars(18);

    finder_tb.append(&sidebar_toggle);
    finder_tb.append(&view_title);

    let tb_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    tb_spacer.set_hexpand(true);
    finder_tb.append(&tb_spacer);

    // macOS Glass Pill Segmented Control: All | Twixtor | Raw | Scenepack
    let seg_capsule = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
    seg_capsule.add_css_class("glass-pill");
    seg_capsule.set_valign(gtk4::Align::Center);
    let seg_all = make_seg_pill("All", true);
    let seg_twixtor = make_seg_pill("Twixtor", false);
    let seg_raw = make_seg_pill("Raw", false);
    let seg_pack = make_seg_pill("Scenepack", false);
    seg_twixtor.set_group(Some(&seg_all));
    seg_raw.set_group(Some(&seg_all));
    seg_pack.set_group(Some(&seg_all));
    seg_capsule.append(&seg_all);
    seg_capsule.append(&seg_twixtor);
    seg_capsule.append(&seg_raw);
    seg_capsule.append(&seg_pack);
    finder_tb.append(&seg_capsule);

    // Filters Glass Pill MenuButton
    let filter_mb = gtk4::MenuButton::new();
    filter_mb.add_css_class("pill-icon-btn");
    let filter_btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    filter_btn_box.append(&sym_icon("preferences-other-symbolic", 13));
    let filter_btn_lbl = gtk4::Label::new(Some("Filters"));
    filter_btn_box.append(&filter_btn_lbl);
    filter_mb.set_child(Some(&filter_btn_box));

    let filter_pop = gtk4::Popover::new();
    filter_pop.add_css_class("macos-pop");
    filter_pop.set_has_arrow(false);
    filter_pop.set_offset(0, 6);
    let pop_body = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    pop_body.set_size_request(268, -1);

    let lbl_q = gtk4::Label::new(Some("Quality"));
    lbl_q.add_css_class("menu-caption");
    lbl_q.set_xalign(0.0);
    pop_body.append(&lbl_q);

    let chk_4k = make_menu_check("4K only");
    let chk_1080 = make_menu_check("1080p or higher");
    let chk_60 = make_menu_check("60fps+");
    let chk_vert = make_menu_check("Vertical (9:16)");
    let chk_wide = make_menu_check("Widescreen (16:9)");
    pop_body.append(&chk_4k);
    pop_body.append(&chk_1080);
    pop_body.append(&chk_60);
    pop_body.append(&chk_vert);
    pop_body.append(&chk_wide);

    let lbl_s = gtk4::Label::new(Some("Options"));
    lbl_s.add_css_class("menu-caption");
    lbl_s.set_xalign(0.0);
    pop_body.append(&lbl_s);

    let chk_sakuga = make_menu_check("Sakuga");
    let chk_nosubs = make_menu_check("No subtitles");
    let chk_stream = make_menu_check("Streamable only");
    pop_body.append(&chk_sakuga);
    pop_body.append(&chk_nosubs);
    pop_body.append(&chk_stream);

    let lbl_d = gtk4::Label::new(Some("Length"));
    lbl_d.add_css_class("menu-caption");
    lbl_d.set_xalign(0.0);
    pop_body.append(&lbl_d);

    let dur_pill = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
    dur_pill.add_css_class("glass-pill");
    dur_pill.set_homogeneous(true);
    dur_pill.set_hexpand(true);
    let dur_any = make_seg_pill("Any", true);
    let dur_short = make_seg_pill("<30s", false);
    let dur_med = make_seg_pill("30s–3m", false);
    let dur_pack = make_seg_pill("3m+", false);
    dur_short.set_group(Some(&dur_any));
    dur_med.set_group(Some(&dur_any));
    dur_pack.set_group(Some(&dur_any));
    dur_pill.append(&dur_any);
    dur_pill.append(&dur_short);
    dur_pill.append(&dur_med);
    dur_pill.append(&dur_pack);
    pop_body.append(&dur_pill);

    let reset_btn = gtk4::Button::with_label("Reset Filters");
    reset_btn.add_css_class("sec-btn");
    reset_btn.set_margin_top(6);
    pop_body.append(&reset_btn);

    filter_pop.set_child(Some(&pop_body));
    filter_mb.set_popover(Some(&filter_pop));
    finder_tb.append(&filter_mb);

    // Sort Glass Pill MenuButton
    let sort_mb = gtk4::MenuButton::new();
    sort_mb.add_css_class("pill-icon-btn");
    let sort_btn_lbl = gtk4::Label::new(Some("Relevance"));
    let sort_btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    sort_btn_box.append(&sort_btn_lbl);
    sort_btn_box.append(&sym_icon("pan-down-symbolic", 12));
    sort_mb.set_child(Some(&sort_btn_box));

    let sort_pop = gtk4::Popover::new();
    sort_pop.add_css_class("macos-pop");
    sort_pop.set_has_arrow(false);
    sort_pop.set_offset(0, 6);
    let sort_list = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    sort_list.set_size_request(148, -1);
    sort_pop.set_child(Some(&sort_list));
    sort_mb.set_popover(Some(&sort_pop));
    finder_tb.append(&sort_mb);

    // Compact Finder-Style Search Capsule on the right
    let search_capsule = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    search_capsule.add_css_class("search-capsule");
    search_capsule.set_size_request(200, 28);
    let search_ic = sym_icon("system-search-symbolic", 13);
    search_ic.set_opacity(0.55);
    let search_entry = gtk4::Entry::new();
    search_entry.add_css_class("search-field");
    search_entry.set_hexpand(true);
    search_entry.set_placeholder_text(Some("Search"));
    let status_spinner = gtk4::Spinner::new();
    status_spinner.set_valign(gtk4::Align::Center);
    status_spinner.set_visible(false);
    search_capsule.append(&search_ic);
    search_capsule.append(&search_entry);
    search_capsule.append(&status_spinner);
    finder_tb.append(&search_capsule);

    // Open ~/Downloads Folder button (only visible in Downloads view)
    let open_dl_folder_btn = gtk4::Button::new();
    open_dl_folder_btn.add_css_class("pill-icon-btn");
    let odf_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    odf_box.append(&sym_icon("folder-open-symbolic", 13));
    odf_box.append(&gtk4::Label::new(Some("Open Folder")));
    open_dl_folder_btn.set_child(Some(&odf_box));
    open_dl_folder_btn.set_visible(false);
    open_dl_folder_btn.connect_clicked(|_| {
        let dir = device_downloads_dir();
        let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
    });
    finder_tb.append(&open_dl_folder_btn);

    // Inspector Toggle Glass Pill
    let inspector_toggle = gtk4::ToggleButton::new();
    inspector_toggle.add_css_class("pill-icon-btn");
    inspector_toggle.set_active(true);
    inspector_toggle.set_child(Some(&sym_icon("sidebar-show-right-symbolic", 14)));
    inspector_toggle.set_tooltip_text(Some("Toggle Inspector (Ctrl+I)"));
    finder_tb.append(&inspector_toggle);

    tb_handle.set_child(Some(&finder_tb));
    right_root.append(&tb_handle);

    // ========================================================================
    // Inner Resizable Paned: Multi-Column Browser / Downloads | Right Inspector
    // ========================================================================
    let inner_paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
    inner_paned.set_shrink_start_child(false);
    inner_paned.set_resize_start_child(true);
    inner_paned.set_shrink_end_child(false);
    inner_paned.set_resize_end_child(false);
    inner_paned.set_vexpand(true);
    inner_paned.set_position(740);

    let center_stack = gtk4::Stack::new();
    center_stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
    center_stack.set_transition_duration(170);
    center_stack.set_vexpand(true);
    center_stack.set_hexpand(true);

    // Multi-Column Media Grid (Fixed-Width Tiles -> Always 3-5 Crisp Columns!)
    let browse_scroll = gtk4::ScrolledWindow::new();
    browse_scroll.set_vexpand(true);
    browse_scroll.set_hexpand(true);
    browse_scroll.set_hscrollbar_policy(gtk4::PolicyType::Never);

    let flow = gtk4::FlowBox::new();
    flow.set_valign(gtk4::Align::Start);
    flow.set_halign(gtk4::Align::Fill);
    flow.set_selection_mode(gtk4::SelectionMode::None);
    flow.set_column_spacing(10);
    flow.set_row_spacing(16);
    flow.set_margin_start(14);
    flow.set_margin_end(14);
    flow.set_margin_top(14);
    flow.set_margin_bottom(14);
    flow.set_min_children_per_line(2);
    flow.set_max_children_per_line(8);
    flow.set_homogeneous(false);

    // Quiet Empty Browse State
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
    browse_stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
    browse_stack.set_transition_duration(160);
    browse_scroll.set_child(Some(&flow));
    browse_stack.add_named(&empty_browse, Some("empty"));
    browse_stack.add_named(&browse_scroll, Some("grid"));
    browse_stack.set_visible_child_name("empty");

    // Device ~/Downloads Folder Browser
    let dl_scroll = gtk4::ScrolledWindow::new();
    dl_scroll.set_vexpand(true);
    dl_scroll.set_hexpand(true);
    let dl_list_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    dl_list_box.set_margin_start(16);
    dl_list_box.set_margin_end(16);
    dl_list_box.set_margin_top(14);
    dl_list_box.set_margin_bottom(14);
    dl_scroll.set_child(Some(&dl_list_box));

    center_stack.add_named(&browse_stack, Some("browse"));
    center_stack.add_named(&dl_scroll, Some("downloads"));
    center_stack.set_visible_child_name("browse");

    // Bottom Finder Status Bar (Item count centered + Tile Zoom Slider on right — matching Screenshot 1!)
    let center_col = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    center_col.set_hexpand(true);
    center_col.set_vexpand(true);
    center_col.append(&center_stack);

    let status_bar = gtk4::CenterBox::new();
    status_bar.add_css_class("status-bar");
    let status_lbl = gtk4::Label::new(Some("0 items"));
    status_lbl.add_css_class("status-text");
    status_bar.set_center_widget(Some(&status_lbl));

    let zoom_slider = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 160.0, 320.0, 8.0);
    zoom_slider.add_css_class("zoom-slider");
    zoom_slider.set_draw_value(false);
    zoom_slider.set_value(224.0);
    zoom_slider.set_size_request(96, -1);
    zoom_slider.set_valign(gtk4::Align::Center);
    zoom_slider.set_tooltip_text(Some("Thumbnail Size"));
    status_bar.set_end_widget(Some(&zoom_slider));
    center_col.append(&status_bar);

    inner_paned.set_start_child(Some(&center_col));

    // ========================================================================
    // Right QuickTime-Style Inspector
    // ========================================================================
    let preview_slot: Rc<RefCell<Option<PreviewPanel>>> = Rc::new(RefCell::new(None));
    let refresh_downloads: Rc<dyn Fn()> = {
        let box_c = dl_list_box.clone();
        let cnt_c = dl_count_lbl.clone();
        let st_lbl = status_lbl.clone();
        let st_ref = state.clone();
        let ps = preview_slot.clone();
        Rc::new(move || {
            let count = populate_device_downloads(&box_c, &cnt_c, ps.clone());
            if st_ref.borrow().view == ActiveView::Downloads {
                st_lbl.set_text(&format!("{count} items in Downloads"));
            }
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
    preview.root.set_size_request(360, -1);
    inner_paned.set_end_child(Some(&preview.root));

    right_root.append(&inner_paned);
    outer_paned.set_end_child(Some(&right_root));

    let app_shell = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    app_shell.add_css_class("app-shell");
    app_shell.set_overflow(gtk4::Overflow::Hidden);
    app_shell.set_hexpand(true);
    app_shell.set_vexpand(true);
    app_shell.append(&outer_paned);
    window.set_child(Some(&app_shell));

    refresh_downloads();

    // ========================================================================
    // Collapsible Sidebar -> 52px Icon Rail (NEVER fully disappears!)
    // ========================================================================
    {
        let st = state.clone();
        let sp = sidebar_pane.clone();
        let op = outer_paned.clone();
        let fav_c = fav_caption.clone();
        let loc_c = loc_caption.clone();
        let src_c = sources_caption.clone();
        let prov_b = provider_stats_box.clone();
        let dl_cnt = dl_count_lbl.clone();
        let tl_b = traffic_bar.clone();
        let rows = Rc::new(collapsible_rows);
        let last_width = Rc::new(RefCell::new(212i32));

        sidebar_toggle.connect_toggled(move |btn| {
            let expanded = btn.is_active();
            st.borrow_mut().sidebar_collapsed = !expanded;
            if expanded {
                sp.remove_css_class("collapsed");
                fav_c.set_visible(true);
                loc_c.set_visible(true);
                dl_cnt.set_visible(true);
                let has_prov = prov_b.first_child().is_some();
                src_c.set_visible(has_prov);
                prov_b.set_visible(true);
                tl_b.set_halign(gtk4::Align::Fill);
                for r in rows.iter() {
                    r.label.set_visible(true);
                    r.inner.set_halign(gtk4::Align::Fill);
                }
                animate_paned(&op, op.position(), (*last_width.borrow()).max(188), 190);
            } else {
                let cur = op.position();
                if cur > 110 {
                    *last_width.borrow_mut() = cur;
                }
                sp.add_css_class("collapsed");
                fav_c.set_visible(false);
                loc_c.set_visible(false);
                src_c.set_visible(false);
                prov_b.set_visible(false);
                dl_cnt.set_visible(false);
                tl_b.set_halign(gtk4::Align::Center);
                for r in rows.iter() {
                    r.label.set_visible(false);
                    r.inner.set_halign(gtk4::Align::Center);
                }
                animate_paned(&op, cur, 58, 190);
            }
        });
    }

    // Collapsible Inspector Toggle (smooth 190ms cubic-out animation)
    {
        let insp = preview.root.clone();
        let ip = inner_paned.clone();
        let last_w = Rc::new(RefCell::new(400i32));
        inspector_toggle.connect_toggled(move |btn| {
            if btn.is_active() {
                let total = ip.width().max(800);
                insp.set_visible(true);
                ip.set_position(total);
                let target = (total - *last_w.borrow()).max(360);
                animate_paned(&ip, total, target, 190);
            } else {
                let total = ip.width();
                let w = total - ip.position();
                if w > 180 {
                    *last_w.borrow_mut() = w;
                }
                insp.set_visible(false);
            }
        });
    }

    // ========================================================================
    // Render Multi-Column Grid + Status Bar
    // ========================================================================
    let update_filter_badge = {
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
        let st_lbl = status_lbl.clone();
        let http_c = http.clone();
        let rt_c = rt.clone();
        let preview_c = preview.clone();
        let insp_toggle = inspector_toggle.clone();
        let ufb = update_filter_badge.clone();

        Rc::new(move || {
            ufb();
            while let Some(child) = flow_c.first_child() {
                flow_c.remove(&child);
            }
            let (filtered, total, cat, sel_id, tw) = {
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
                    s.selected_clip_id.clone(),
                    s.tile_width,
                )
            };

            if st.borrow().view == ActiveView::Browse {
                if total == 0 {
                    st_lbl.set_text("0 items");
                } else if filtered.len() == total {
                    st_lbl.set_text(&format!("{} items", filtered.len()));
                } else {
                    st_lbl.set_text(&format!("{} of {} items", filtered.len(), total));
                }
            }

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
                let tile = build_clip_tile(
                    clip,
                    tw,
                    is_sel,
                    http_c.clone(),
                    rt_c.clone(),
                    on_sel.clone(),
                );
                if is_sel {
                    *active_tile.borrow_mut() = Some(tile.clone());
                }
                flow_c.append(&tile);
            }
        })
    };

    // Finder Bottom-Right Zoom Slider -> live resizes grid thumbnails!
    {
        let st = state.clone();
        let rd = render_grid.clone();
        zoom_slider.connect_value_changed(move |sc| {
            let new_w = sc.value().round() as i32;
            let changed = {
                let mut s = st.borrow_mut();
                if (s.tile_width - new_w).abs() >= 8 {
                    s.tile_width = new_w;
                    !s.raw_results.is_empty()
                } else {
                    false
                }
            };
            if changed {
                rd();
            }
        });
    }

    // Populate Sort Popover
    for &ord in SortOrder::ALL {
        let b = gtk4::Button::with_label(ord.label());
        b.add_css_class("menu-row");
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
        let seg_c = seg_capsule.clone();
        let f_mb = filter_mb.clone();
        let s_mb = sort_mb.clone();
        let odf = open_dl_folder_btn.clone();
        let zm = zoom_slider.clone();
        let vt = view_title.clone();
        let dl_b = downloads_btn.clone();
        let cats = all_cat_btns.clone();

        Rc::new(move || {
            let text = entry.text().trim().to_string();
            if text.is_empty() {
                return;
            }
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
            vt.set_text(&text);
            cstack.set_visible_child_name("browse");
            seg_c.set_visible(true);
            f_mb.set_visible(true);
            s_mb.set_visible(true);
            zm.set_visible(true);
            odf.set_visible(false);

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
                let collapsed = st_done.borrow().sidebar_collapsed;
                cap_done.set_visible(!collapsed && !outcome.provider_stats.is_empty());

                for (name, n) in &outcome.provider_stats {
                    let btn = gtk4::Button::new();
                    btn.add_css_class("side-item");
                    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
                    let l1 = gtk4::Label::new(Some(name));
                    l1.set_hexpand(true);
                    l1.set_xalign(0.0);
                    let l2 = gtk4::Label::new(Some(&n.to_string()));
                    l2.add_css_class("side-count");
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

    // Wire Category Buttons
    for (cat, btn) in all_cat_btns.iter() {
        let cat_val = *cat;
        let btns_ref = all_cat_btns.clone();
        let dl_b = downloads_btn.clone();
        let st = state.clone();
        let entry = search_entry.clone();
        let vt = view_title.clone();
        let ts = trigger_search.clone();
        let cstack = center_stack.clone();
        let seg_c = seg_capsule.clone();
        let f_mb = filter_mb.clone();
        let s_mb = sort_mb.clone();
        let odf = open_dl_folder_btn.clone();
        let zm = zoom_slider.clone();
        let rd = render_grid.clone();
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
            seg_c.set_visible(true);
            f_mb.set_visible(true);
            s_mb.set_visible(true);
            zm.set_visible(true);
            odf.set_visible(false);
            entry.set_placeholder_text(Some(cat_val.placeholder()));
            if entry.text().trim().is_empty() {
                vt.set_text(cat_val.label());
                rd();
            } else {
                ts();
            }
        });
    }

    // Wire Real Device ~/Downloads Sidebar Button
    {
        let btns_ref = all_cat_btns.clone();
        let st = state.clone();
        let cstack = center_stack.clone();
        let vt = view_title.clone();
        let seg_c = seg_capsule.clone();
        let f_mb = filter_mb.clone();
        let s_mb = sort_mb.clone();
        let odf = open_dl_folder_btn.clone();
        let zm = zoom_slider.clone();
        let rf = refresh_downloads.clone();
        downloads_btn.connect_clicked(move |b| {
            for (_, cb) in btns_ref.iter() {
                cb.remove_css_class("active");
            }
            b.add_css_class("active");
            st.borrow_mut().view = ActiveView::Downloads;
            vt.set_text("Downloads");
            seg_c.set_visible(false);
            f_mb.set_visible(false);
            s_mb.set_visible(false);
            zm.set_visible(false);
            odf.set_visible(true);
            rf();
            cstack.set_visible_child_name("downloads");
        });
    }

    // Wire Segmented Control & Popover Filters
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

    // Keyboard Shortcuts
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

fn category_icon(cat: Category) -> &'static str {
    match cat {
        Category::Universal => "view-grid-symbolic",
        Category::Anime => "starred-symbolic",
        Category::Sports => "media-playlist-consecutive-symbolic",
        Category::ActorsMovies => "camera-video-symbolic",
        Category::CarsBikes => "multimedia-player-symbolic",
    }
}

fn make_traffic(class: &str) -> gtk4::Button {
    let b = gtk4::Button::new();
    b.add_css_class("traffic");
    b.add_css_class(class);
    b.set_valign(gtk4::Align::Center);
    b.set_halign(gtk4::Align::Center);
    b.set_size_request(12, 12);
    b
}

/// 60/120fps Apple cubic-out eased Paned slide animation
fn animate_paned(paned: &gtk4::Paned, from: i32, to: i32, duration_ms: u64) {
    if from == to {
        return;
    }
    let started = std::time::Instant::now();
    let dur = duration_ms.max(1) as f64;
    paned.add_tick_callback(move |p, _clock| {
        let t = (started.elapsed().as_secs_f64() * 1000.0 / dur).clamp(0.0, 1.0);
        // Apple ease-out cubic deceleration
        let eased = 1.0 - (1.0 - t).powi(3);
        let cur = from as f64 + (to - from) as f64 * eased;
        p.set_position(cur.round() as i32);
        if t >= 1.0 {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

fn make_sidebar_nav(icon: &str, text: &str) -> (gtk4::Button, SidebarRowWidgets) {
    let b = gtk4::Button::new();
    b.add_css_class("side-item");
    b.set_tooltip_text(Some(text));
    let inner = gtk4::Box::new(gtk4::Orientation::Horizontal, 9);
    let ic = sym_icon(icon, 14);
    let lbl = gtk4::Label::new(Some(text));
    lbl.set_hexpand(true);
    lbl.set_xalign(0.0);
    lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    inner.append(&ic);
    inner.append(&lbl);
    b.set_child(Some(&inner));
    (b, SidebarRowWidgets { label: lbl, inner })
}

fn make_seg_pill(label: &str, active: bool) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::with_label(label);
    b.add_css_class("seg-pill");
    b.set_valign(gtk4::Align::Center);
    b.set_active(active);
    b
}

fn make_menu_check(label: &str) -> gtk4::CheckButton {
    let c = gtk4::CheckButton::with_label(label);
    c.add_css_class("menu-check");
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

fn device_downloads_dir() -> PathBuf {
    let dir = clipforge_downloads_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Lists ONLY clips downloaded by ClipForge in `~/Downloads/ClipForge/`
/// (never touches or exposes unrelated personal files in `~/Downloads`).
fn populate_device_downloads(
    list_box: &gtk4::Box,
    count_lbl: &gtk4::Label,
    preview_slot: Rc<RefCell<Option<PreviewPanel>>>,
) -> usize {
    while let Some(ch) = list_box.first_child() {
        list_box.remove(&ch);
    }

    let dl_dir = device_downloads_dir();
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dl_dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if !matches!(
                ext.as_str(),
                "mp4" | "mov" | "mkv" | "webm" | "m4v" | "avi"
            ) {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                files.push((path, meta.len(), mtime));
            }
        }
    }
    files.sort_by(|a, b| b.2.cmp(&a.2));

    let total = files.len();
    if total == 0 {
        count_lbl.set_text("");
        let empty = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        empty.set_valign(gtk4::Align::Center);
        empty.set_halign(gtk4::Align::Center);
        empty.set_vexpand(true);
        empty.set_margin_top(120);
        let ic = sym_icon("folder-download-symbolic", 28);
        ic.add_css_class("empty-icon");
        let lbl = gtk4::Label::new(Some("No video files in Downloads"));
        lbl.add_css_class("empty-label");
        empty.append(&ic);
        empty.append(&lbl);
        list_box.append(&empty);
        return 0;
    }

    count_lbl.set_text(&total.to_string());

    for (path, size_bytes, _) in files {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        row.add_css_class("file-row");

        let drag_zone = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        drag_zone.set_hexpand(true);
        drag_zone.set_cursor_from_name(Some("grab"));
        drag_zone.set_tooltip_text(Some("Drag file into editor"));
        drag_zone.append(&sym_icon("list-drag-handle-symbolic", 14));

        let fname = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "video".into());
        let text_col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        text_col.set_hexpand(true);
        let t = gtk4::Label::new(Some(&fname));
        t.add_css_class("tile-title");
        t.set_margin_top(0);
        t.set_xalign(0.0);
        t.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);

        let sub = gtk4::Label::new(Some(&format!("{:.1} MB", size_bytes as f64 / 1_048_576.0)));
        sub.add_css_class("tile-meta");
        sub.set_xalign(0.0);
        text_col.append(&t);
        text_col.append(&sub);
        drag_zone.append(&text_col);

        // Clicking row previews in Inspector
        let click = gtk4::GestureClick::new();
        {
            let ps = preview_slot.clone();
            let p_c = path.clone();
            click.connect_released(move |_, _, _, _| {
                if let Some(p) = ps.borrow().as_ref() {
                    p.play_disk_file(&p_c, size_bytes);
                }
            });
        }
        drag_zone.add_controller(click);
        attach_file_drag_source(&drag_zone, path.clone());
        row.append(&drag_zone);

        // Copy real file
        let copy_b = gtk4::Button::new();
        copy_b.add_css_class("flat-btn");
        copy_b.set_child(Some(&sym_icon("edit-copy-symbolic", 14)));
        copy_b.set_tooltip_text(Some("Copy File"));
        {
            let p = path.clone();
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

        // Open in Files
        let rev_b = gtk4::Button::new();
        rev_b.add_css_class("flat-btn");
        rev_b.set_child(Some(&sym_icon("folder-open-symbolic", 14)));
        rev_b.set_tooltip_text(Some("Show in Files"));
        {
            let parent = path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| path.clone());
            rev_b.connect_clicked(move |_| {
                let _ = std::process::Command::new("xdg-open").arg(&parent).spawn();
            });
        }
        row.append(&rev_b);

        // Move file safely to system Trash (never permanent rm)
        let del_b = gtk4::Button::new();
        del_b.add_css_class("flat-btn");
        del_b.set_child(Some(&sym_icon("edit-delete-symbolic", 14)));
        del_b.set_tooltip_text(Some("Move to Trash"));
        {
            let p = path.clone();
            let lb = list_box.clone();
            let cl = count_lbl.clone();
            let ps = preview_slot.clone();
            del_b.connect_clicked(move |_| {
                let gfile = gio::File::for_path(&p);
                let _ = gfile.trash(gio::Cancellable::NONE);
                populate_device_downloads(&lb, &cl, ps.clone());
            });
        }
        row.append(&del_b);

        list_box.append(&row);
    }

    total
}
