mod cache;
mod config;
mod media;
mod model;
mod providers;
mod ui;

use crate::cache::CacheManager;
use crate::config::AppConfig;
use crate::model::{Category, ExportCodec, SearchModifiers, SearchQuery, SortOrder};
use gtk4::gdk;
use gtk4::prelude::*;
use std::sync::Arc;

const APP_ID: &str = "io.clipforge.App";
const STYLE_CSS: &str = include_str!("ui/style.css");

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("Failed to start Tokio runtime");
    let rt_handle = rt.handle().clone();

    let config = AppConfig::load();
    let cache = Arc::new(
        CacheManager::open(config.max_cache_mb).expect("Failed to initialize ClipForge cache DB"),
    );

    // Optional headless end-to-end verification mode (`clipforge --selftest`)
    if std::env::args().any(|a| a == "--selftest") {
        rt.block_on(run_selftest(config, cache));
        return;
    }

    let app = gtk4::Application::builder().application_id(APP_ID).build();

    app.connect_startup(|_| {
        if let Some(settings) = gtk4::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(true);
        }
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(STYLE_CSS);
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });

    app.connect_activate(move |app| {
        let win =
            ui::window::build_main_window(app, rt_handle.clone(), config.clone(), cache.clone());
        win.present();
    });

    app.run();
}

async fn run_selftest(config: AppConfig, cache: Arc<CacheManager>) {
    let client = providers::build_http_client();
    let cases = [
        ("gojo", Category::Anime),
        ("max verstappen", Category::Sports),
        ("porsche gt3rs", Category::CarsBikes),
        ("batman", Category::ActorsMovies),
    ];

    let mut direct_clip = None;
    for (q, cat) in cases {
        let outcome = providers::aggregate_search(
            client.clone(),
            SearchQuery {
                text: q.to_string(),
                category: cat,
                modifiers: SearchModifiers::default(),
                sort: SortOrder::Relevance,
            },
            config.clone(),
        )
        .await;
        println!(
            "[selftest] query='{q}' ({:?}) -> {} clips in {}ms | sources={:?}",
            cat,
            outcome.results.len(),
            outcome.elapsed_ms,
            outcome.provider_stats
        );
        if direct_clip.is_none() {
            direct_clip = outcome
                .results
                .iter()
                .find(|c| c.direct_video_url.is_some())
                .cloned();
        }
    }

    if let Some(clip) = direct_clip {
        println!(
            "[selftest] Testing zero-waste byte-range trim on '{}' ({})",
            clip.title, clip.source_name
        );
        match media::trimmer::trim_and_grab(&clip, "selftest", 1.0, 3.0, ExportCodec::Mp4H264, &cache)
            .await
        {
            Ok(cached) => {
                println!(
                    "[selftest] TRIM OK -> {:?} ({:.2} KB)",
                    cached.file_path,
                    cached.size_bytes as f64 / 1024.0
                );
                let _ = cache.delete_clip(&cached.id);
            }
            Err(e) => {
                eprintln!("[selftest] TRIM ERR: {e}");
                std::process::exit(1);
            }
        }
    } else {
        eprintln!("[selftest] No direct MP4 clip found to test trim");
        std::process::exit(1);
    }
}
