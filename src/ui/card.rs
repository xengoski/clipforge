use crate::config::AppConfig;
use crate::model::ClipResult;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use reqwest::Client;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::rc::Rc;

/// Borderless Apple TV / Final Cut Pro style media tile.
/// Clean 16:9 thumbnail, single subtle duration stamp, crisp title, quiet single-line metadata.
pub fn build_clip_tile<F>(
    clip: ClipResult,
    selected: bool,
    http: Client,
    rt: tokio::runtime::Handle,
    on_select: Rc<F>,
) -> gtk4::Box
where
    F: Fn(ClipResult, gtk4::Box) + 'static,
{
    let tile = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    tile.add_css_class("clip-tile");
    if selected {
        tile.add_css_class("selected");
    }
    tile.set_hexpand(true);

    // 16:9 aspect-locked thumbnail frame
    let aspect = gtk4::AspectFrame::new(0.5, 0.5, 16.0 / 9.0, false);
    aspect.set_hexpand(true);

    let overlay = gtk4::Overlay::new();
    overlay.add_css_class("thumb-wrap");
    overlay.set_overflow(gtk4::Overflow::Hidden);

    let picture = gtk4::Picture::new();
    picture.set_content_fit(gtk4::ContentFit::Cover);
    picture.set_can_shrink(true);
    picture.set_size_request(180, 101);
    overlay.set_child(Some(&picture));

    // Single quiet duration stamp in bottom-right
    if clip.duration_secs.is_some() {
        let dur_lbl = gtk4::Label::new(Some(&clip.duration_label()));
        dur_lbl.add_css_class("dur-stamp");
        dur_lbl.set_halign(gtk4::Align::End);
        dur_lbl.set_valign(gtk4::Align::End);
        dur_lbl.set_margin_end(6);
        dur_lbl.set_margin_bottom(6);
        overlay.add_overlay(&dur_lbl);
    }

    aspect.set_child(Some(&overlay));
    tile.append(&aspect);

    // Title
    let title = gtk4::Label::new(Some(&clip.title));
    title.add_css_class("tile-title");
    title.set_xalign(0.0);
    title.set_lines(2);
    title.set_wrap(true);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    tile.append(&title);

    // Quiet single metadata line: Source · Resolution · Kind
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
    meta.add_css_class("tile-sub");
    meta.set_xalign(0.0);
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
