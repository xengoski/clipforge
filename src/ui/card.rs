use crate::config::AppConfig;
use crate::model::ClipResult;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use reqwest::Client;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::rc::Rc;

pub fn build_clip_card<F>(
    clip: ClipResult,
    http: Client,
    rt: tokio::runtime::Handle,
    on_select: Rc<F>,
) -> gtk4::Box
where
    F: Fn(ClipResult) + 'static,
{
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    card.add_css_class("clip-card");
    card.set_size_request(238, 212);
    card.set_hexpand(true);

    // Thumbnail area with overlays (Duration + Resolution + Streamable indicator)
    let overlay = gtk4::Overlay::new();
    overlay.add_css_class("thumb-frame");
    overlay.set_overflow(gtk4::Overflow::Hidden);
    overlay.set_size_request(222, 128);

    let picture = gtk4::Picture::new();
    picture.set_content_fit(gtk4::ContentFit::Cover);
    picture.set_can_shrink(true);
    picture.set_size_request(222, 128);
    overlay.set_child(Some(&picture));

    // Top-left: Source + Streamable badge
    let top_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    top_row.set_halign(gtk4::Align::Start);
    top_row.set_valign(gtk4::Align::Start);
    top_row.set_margin_start(6);
    top_row.set_margin_top(6);

    let kind_lbl = gtk4::Label::new(Some(clip.kind.label()));
    kind_lbl.add_css_class("pill-badge");
    kind_lbl.add_css_class(clip.kind.badge_class());
    top_row.append(&kind_lbl);

    if let Some(res) = clip.resolution_badge() {
        let res_lbl = gtk4::Label::new(Some(&res));
        res_lbl.add_css_class("pill-badge");
        res_lbl.add_css_class("badge-res");
        top_row.append(&res_lbl);
    }
    overlay.add_overlay(&top_row);

    // Bottom-right: Duration / Pack label
    let dur_lbl = gtk4::Label::new(Some(&clip.duration_label()));
    dur_lbl.add_css_class("pill-badge");
    dur_lbl.add_css_class("badge-dark");
    dur_lbl.set_halign(gtk4::Align::End);
    dur_lbl.set_valign(gtk4::Align::End);
    dur_lbl.set_margin_end(6);
    dur_lbl.set_margin_bottom(6);
    overlay.add_overlay(&dur_lbl);

    // Bottom-left: Instant stream vs External pack indicator
    let mode_text = if clip.direct_video_url.is_some() {
        "⚡ Direct MP4"
    } else if clip.ytdlp_streamable {
        "▶ Stream"
    } else {
        "↗ Pack Page"
    };
    let mode_lbl = gtk4::Label::new(Some(mode_text));
    mode_lbl.add_css_class("pill-badge");
    mode_lbl.add_css_class("badge-dark");
    mode_lbl.set_halign(gtk4::Align::Start);
    mode_lbl.set_valign(gtk4::Align::End);
    mode_lbl.set_margin_start(6);
    mode_lbl.set_margin_bottom(6);
    overlay.add_overlay(&mode_lbl);

    card.append(&overlay);

    // Title
    let title = gtk4::Label::new(Some(&clip.title));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    title.set_lines(2);
    title.set_wrap(true);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    card.append(&title);

    // Meta line (Source · Author · FPS/Size)
    let mut meta_parts = vec![clip.source_name.clone()];
    if !clip.channel_or_author.is_empty() && clip.channel_or_author != clip.source_name {
        meta_parts.push(clip.channel_or_author.clone());
    }
    if let Some(fps) = clip.fps {
        meta_parts.push(format!("{fps}fps"));
    }
    if let Some(sz) = &clip.size_label {
        meta_parts.push(sz.clone());
    }
    let meta = gtk4::Label::new(Some(&meta_parts.join(" · ")));
    meta.add_css_class("card-meta");
    meta.set_xalign(0.0);
    meta.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    card.append(&meta);

    // Async cached thumbnail loader (zero UI blocking)
    if let Some(thumb_url) = clip.thumbnail_url.clone() {
        let weak_pic = picture.downgrade();
        let (tx, rx) = tokio::sync::oneshot::channel::<PathBuf>();
        rt.spawn(async move {
            if let Some(local_path) = fetch_cached_thumb(&http, &thumb_url).await {
                let _ = tx.send(local_path);
            }
        });
        glib::MainContext::default().spawn_local(async move {
            if let Ok(path) = rx.await {
                if let Some(pic) = weak_pic.upgrade() {
                    if let Ok(tex) = gdk::Texture::from_filename(&path) {
                        pic.set_paintable(Some(&tex));
                    }
                }
            }
        });
    }

    // Click gesture to open in embedded libmpv preview & trimmer
    let click = gtk4::GestureClick::new();
    let clip_clone = clip.clone();
    click.connect_released(move |_, _, _, _| {
        on_select(clip_clone.clone());
    });
    card.add_controller(click);

    card
}

async fn fetch_cached_thumb(client: &Client, url: &str) -> Option<PathBuf> {
    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    let h = hasher.finalize();
    let name = format!("{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}.img", h[0], h[1], h[2], h[3], h[4], h[5]);
    let path = AppConfig::thumbs_cache_dir().join(name);
    if path.exists() {
        return Some(path);
    }
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.len() < 100 || bytes.len() > 4_000_000 {
        return None;
    }
    let _ = tokio::fs::create_dir_all(AppConfig::thumbs_cache_dir()).await;
    tokio::fs::write(&path, &bytes).await.ok()?;
    Some(path)
}
