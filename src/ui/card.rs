use crate::config::AppConfig;
use crate::model::ClipResult;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use reqwest::Client;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::rc::Rc;

/// Fixed-width multi-column media tile (eliminates GTK FlowBox single-column collapse).
/// Width is driven directly by the Finder bottom-right zoom slider.
pub fn build_clip_tile<F>(
    clip: ClipResult,
    tile_width: i32,
    selected: bool,
    http: Client,
    rt: tokio::runtime::Handle,
    on_select: Rc<F>,
) -> gtk4::Box
where
    F: Fn(ClipResult, gtk4::Box) + 'static,
{
    let thumb_w = tile_width.clamp(150, 340);
    let thumb_h = (thumb_w * 9) / 16;

    let tile = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    tile.add_css_class("media-tile");
    if selected {
        tile.add_css_class("selected");
    }
    tile.set_halign(gtk4::Align::Start);
    tile.set_valign(gtk4::Align::Start);
    tile.set_size_request(thumb_w + 12, -1);

    // Crisp 16:9 thumbnail box
    let overlay = gtk4::Overlay::new();
    overlay.add_css_class("thumb-box");
    overlay.set_overflow(gtk4::Overflow::Hidden);
    overlay.set_size_request(thumb_w, thumb_h);
    overlay.set_halign(gtk4::Align::Start);
    overlay.set_valign(gtk4::Align::Start);

    let picture = gtk4::Picture::new();
    picture.set_content_fit(gtk4::ContentFit::Cover);
    picture.set_can_shrink(true);
    picture.set_size_request(thumb_w, thumb_h);
    overlay.set_child(Some(&picture));

    if clip.duration_secs.is_some() {
        let dur_lbl = gtk4::Label::new(Some(&clip.duration_label()));
        dur_lbl.add_css_class("dur-badge");
        dur_lbl.set_halign(gtk4::Align::End);
        dur_lbl.set_valign(gtk4::Align::End);
        dur_lbl.set_margin_end(6);
        dur_lbl.set_margin_bottom(6);
        overlay.add_overlay(&dur_lbl);
    }

    tile.append(&overlay);

    // Constrained-width 2-line title so FlowBox packs 3-5 clean columns per row
    let max_chars = (thumb_w / 8).clamp(16, 40);
    let title = gtk4::Label::new(Some(&clip.title));
    title.add_css_class("tile-title");
    title.set_xalign(0.0);
    title.set_lines(2);
    title.set_wrap(true);
    title.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    title.set_width_chars(max_chars.min(22));
    title.set_max_width_chars(max_chars);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    tile.append(&title);

    // Single quiet metadata line
    let mut parts = vec![clip.source_name.clone()];
    if let Some(res) = clip.resolution_badge() {
        parts.push(res);
    }
    if let Some(fps) = clip.fps {
        if fps >= 60 {
            parts.push(format!("{fps}fps"));
        }
    }
    parts.push(clip.kind.label().to_string());

    let meta = gtk4::Label::new(Some(&parts.join(" · ")));
    meta.add_css_class("tile-meta");
    meta.set_xalign(0.0);
    meta.set_max_width_chars(max_chars);
    meta.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    tile.append(&meta);

    // Async cached thumbnail loader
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

    let click = gtk4::GestureClick::new();
    let clip_c = clip.clone();
    let tile_c = tile.clone();
    click.connect_released(move |_, _, _, _| {
        on_select(clip_c.clone(), tile_c.clone());
    });
    tile.add_controller(click);

    tile
}

async fn fetch_cached_thumb(client: &Client, url: &str) -> Option<PathBuf> {
    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    let h = hasher.finalize();
    let name = format!(
        "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}.img",
        h[0], h[1], h[2], h[3], h[4], h[5]
    );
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
