pub mod editpacks;
pub mod others;
pub mod sakugabooru;
pub mod youtube;

use crate::config::AppConfig;
use crate::model::{
    Category, ClipKind, ClipResult, DurationFilter, SearchModifiers, SearchQuery, SortOrder,
};
use reqwest::Client;
use std::collections::HashSet;
use std::time::Duration;
use tokio::task::JoinSet;

pub const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

pub fn build_http_client() -> Client {
    Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(9))
        .connect_timeout(Duration::from_secs(5))
        .pool_max_idle_per_host(8)
        .build()
        .unwrap_or_else(|_| Client::new())
}

#[derive(Debug, Clone)]
pub struct SearchOutcome {
    pub results: Vec<ClipResult>,
    pub provider_stats: Vec<(String, usize)>,
    pub elapsed_ms: u128,
}

pub async fn aggregate_search(
    client: Client,
    query: SearchQuery,
    config: AppConfig,
) -> SearchOutcome {
    let started = std::time::Instant::now();
    let trimmed = query.text.trim();
    if trimmed.is_empty() {
        return SearchOutcome {
            results: vec![],
            provider_stats: vec![],
            elapsed_ms: 0,
        };
    }

    let mut set: JoinSet<(String, Vec<ClipResult>)> = JoinSet::new();

    // 1. YouTube (pure-Rust ytInitialData — fast, universal, category-tuned)
    if config.provider_enabled("youtube") {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(8),
                youtube::search(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("YouTube".to_string(), res)
        });
    }

    // 2. EditPacks (direct streamable HTTP Range MP4 scenepacks!)
    if config.provider_enabled("editpacks")
        && matches!(
            query.category,
            Category::Universal | Category::Anime | Category::ActorsMovies | Category::Sports
        )
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(8),
                editpacks::search(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("EditPacks".to_string(), res)
        });
    }

    // 3. Sakugabooru (direct MP4 anime sakuga)
    if config.provider_enabled("sakugabooru")
        && matches!(query.category, Category::Universal | Category::Anime)
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(7),
                sakugabooru::search(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("Sakugabooru".to_string(), res)
        });
    }

    // 4. AnimeClipsRaw (WP-JSON anime Twixtor & raw packs)
    if config.provider_enabled("animeclipsraw")
        && matches!(query.category, Category::Universal | Category::Anime)
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(7),
                others::search_animeclipsraw(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("AnimeClipsRaw".to_string(), res)
        });
    }

    // 5. 411 Scenepacks (scenepacks.com character & show directory)
    if config.provider_enabled("scenepacks")
        && matches!(
            query.category,
            Category::Universal | Category::Anime | Category::ActorsMovies | Category::Sports
        )
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(7),
                others::search_scenepacks(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("411Scenepacks".to_string(), res)
        });
    }

    // 6. Clip.cafe (Movies / TV / Actors scenes)
    if config.provider_enabled("clipcafe")
        && matches!(query.category, Category::Universal | Category::ActorsMovies)
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(7),
                others::search_clipcafe(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("Clip.cafe".to_string(), res)
        });
    }

    // 7. PradumnaFX (4K raw car/bike packs)
    if config.provider_enabled("pradumnafx")
        && matches!(query.category, Category::Universal | Category::CarsBikes)
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(7),
                others::search_pradumnafx(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("PradumnaFX".to_string(), res)
        });
    }

    // 8. Dailymotion JSON API (Sports, Cars, Bikes, Universal)
    if config.provider_enabled("dailymotion")
        && matches!(
            query.category,
            Category::Universal | Category::Sports | Category::CarsBikes | Category::ActorsMovies
        )
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(7),
                others::search_dailymotion(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("Dailymotion".to_string(), res)
        });
    }

    // 9. PeerTube SepiaSearch (Universal open video)
    if config.provider_enabled("peertube")
        && matches!(query.category, Category::Universal | Category::CarsBikes | Category::Sports)
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(6),
                others::search_peertube(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("PeerTube".to_string(), res)
        });
    }

    // 10. Internet Archive (Classic film, motorsports, universal)
    if config.provider_enabled("archive")
        && matches!(query.category, Category::Universal | Category::ActorsMovies | Category::CarsBikes)
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(6),
                others::search_archive(&c, &q),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("Archive.org".to_string(), res)
        });
    }

    // 11. Optional Pexels API if user configured key
    if let Some(key) = config.pexels_api_key.clone().filter(|k| !k.trim().is_empty()) {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move {
            let res = tokio::time::timeout(
                Duration::from_secs(7),
                others::search_pexels(&c, &q, &key),
            )
            .await
            .ok()
            .unwrap_or_default();
            ("Pexels".to_string(), res)
        });
    }

    let mut all = Vec::new();
    let mut provider_stats = Vec::new();

    while let Some(joined) = set.join_next().await {
        if let Ok((name, items)) = joined {
            if !items.is_empty() {
                provider_stats.push((name, items.len()));
                all.extend(items);
            }
        }
    }

    provider_stats.sort_by(|a, b| b.1.cmp(&a.1));

    // Deduplicate by page_url and normalized title+source
    let mut seen_urls = HashSet::new();
    let mut deduped = Vec::with_capacity(all.len());
    for mut item in all {
        if !seen_urls.insert(item.page_url.clone()) {
            continue;
        }
        item.relevance_score = score_clip(&item, &query, &config);
        deduped.push(item);
    }

    sort_clips(&mut deduped, query.sort);

    SearchOutcome {
        results: deduped,
        provider_stats,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

/// Instant zero-latency client-side filter over fetched clips (Twixtor, Scenepack, Raw/Logoless,
/// Sakuga, No Subs, 4K, 1080p+, 60fps, 9:16/16:9, Streamable Only, Source, Duration).
pub fn filter_clips(
    clips: &[ClipResult],
    mods: &SearchModifiers,
    direct_only: bool,
    source_filter: Option<&str>,
    dur_filter: DurationFilter,
    sort: SortOrder,
) -> Vec<ClipResult> {
    let mut out: Vec<ClipResult> = clips
        .iter()
        .filter(|c| {
            if direct_only && !c.is_streamable() {
                return false;
            }
            if let Some(src) = source_filter {
                if !c.source_name.eq_ignore_ascii_case(src) {
                    return false;
                }
            }
            if !dur_filter.matches(c.duration_secs) {
                return false;
            }
            let title_l = c.title.to_lowercase();
            // Kind filters act as OR among enabled kind chips (e.g. Twixtor OR Scenepack)
            if mods.any_kind_filter() {
                let mut kind_ok = false;
                if mods.twixtor
                    && (c.kind == ClipKind::Twixtor
                        || title_l.contains("twixtor")
                        || title_l.contains("flowframe")
                        || title_l.contains("slowmo")
                        || title_l.contains("slow mo"))
                {
                    kind_ok = true;
                }
                if mods.scenepack
                    && (c.kind == ClipKind::Scenepack
                        || title_l.contains("scenepack")
                        || title_l.contains("scene pack")
                        || title_l.contains("pack"))
                {
                    kind_ok = true;
                }
                if mods.raw_logoless
                    && (c.kind == ClipKind::RawLogoless
                        || title_l.contains("raw")
                        || title_l.contains("logoless")
                        || title_l.contains("clean")
                        || title_l.contains("ungraded"))
                {
                    kind_ok = true;
                }
                if mods.sakuga
                    && (c.kind == ClipKind::Sakuga || c.source_name == "Sakugabooru" || title_l.contains("sakuga"))
                {
                    kind_ok = true;
                }
                if !kind_ok {
                    return false;
                }
            }
            if mods.no_subs
                && (title_l.contains("eng sub") || title_l.contains("subbed") || title_l.contains("subtitles"))
            {
                return false;
            }
            if mods.four_k && c.resolution_height.unwrap_or(0) < 2160 && !title_l.contains("4k") {
                return false;
            }
            if mods.hd_1080p && c.resolution_height.unwrap_or(0) < 1080 && !title_l.contains("1080") && !title_l.contains("4k") {
                return false;
            }
            if mods.sixty_fps
                && c.fps.unwrap_or(0) < 60
                && !title_l.contains("60fps")
                && !title_l.contains("60 fps")
                && !title_l.contains("twixtor")
            {
                return false;
            }
            if mods.vertical && c.aspect_vertical != Some(true) && !title_l.contains("vertical") && !title_l.contains("9:16") {
                return false;
            }
            if mods.widescreen && c.aspect_vertical == Some(true) {
                return false;
            }
            true
        })
        .cloned()
        .collect();

    sort_clips(&mut out, sort);
    out
}

pub fn infer_clip_metadata(title: &str) -> (ClipKind, Option<u32>, Option<u32>, Option<bool>) {
    let lower = title.to_lowercase();
    let kind = if lower.contains("twixtor") || lower.contains("flowframes") || lower.contains("slowmo") || lower.contains("slow mo") {
        ClipKind::Twixtor
    } else if lower.contains("scenepack") || lower.contains("scene pack") || lower.contains("scp") || lower.contains("pack") {
        ClipKind::Scenepack
    } else if lower.contains("sakuga") {
        ClipKind::Sakuga
    } else if lower.contains("logoless") || lower.contains("raw") || lower.contains("no watermark") || lower.contains("clean") || lower.contains("ungraded") {
        ClipKind::RawLogoless
    } else {
        ClipKind::Scene
    };

    let height = if lower.contains("4k") || lower.contains("2160p") || lower.contains("uhd") {
        Some(2160)
    } else if lower.contains("1440p") || lower.contains("2k") {
        Some(1440)
    } else if lower.contains("1080p") || lower.contains("fhd") || lower.contains("hd") {
        Some(1080)
    } else if lower.contains("720p") {
        Some(720)
    } else {
        None
    };

    let fps = if lower.contains("120fps") || lower.contains("120 fps") {
        Some(120)
    } else if lower.contains("60fps") || lower.contains("60 fps") || lower.contains("twixtor") {
        Some(60)
    } else {
        None
    };

    let vertical = if lower.contains("9:16") || lower.contains("vertical") || lower.contains("shorts") || lower.contains("tiktok") || lower.contains("reels") {
        Some(true)
    } else if lower.contains("16:9") || lower.contains("widescreen") || lower.contains("horizontal") {
        Some(false)
    } else {
        None
    };

    (kind, height, fps, vertical)
}

fn score_clip(item: &ClipResult, query: &SearchQuery, config: &AppConfig) -> f64 {
    let mut score = item.relevance_score;
    let title_l = item.title.to_lowercase();
    let author_l = item.channel_or_author.to_lowercase();

    // Token matches in title
    for token in query.text.to_lowercase().split_whitespace() {
        if token.len() < 2 {
            continue;
        }
        if title_l.contains(token) {
            score += 18.0;
        }
    }

    // Direct streamability gets huge boost for zero-download preview + trim workflow
    if item.direct_video_url.is_some() {
        score += 24.0;
    } else if item.ytdlp_streamable {
        score += 16.0;
    }

    // Quality & FPS bonus
    if let Some(h) = item.resolution_height {
        if h >= 2160 {
            score += 16.0;
        } else if h >= 1080 {
            score += 9.0;
        }
    }
    if item.fps.unwrap_or(0) >= 60 {
        score += 6.0;
    }

    // Modifier alignment
    if query.modifiers.twixtor && item.kind == ClipKind::Twixtor {
        score += 22.0;
    }
    if query.modifiers.scenepack && item.kind == ClipKind::Scenepack {
        score += 22.0;
    }
    if query.modifiers.raw_logoless && item.kind == ClipKind::RawLogoless {
        score += 22.0;
    }
    if query.modifiers.four_k && item.resolution_height.unwrap_or(0) >= 2160 {
        score += 15.0;
    }
    if query.modifiers.vertical && item.aspect_vertical == Some(true) {
        score += 14.0;
    }

    // Edit-friendly keywords boost
    for kw in ["twixtor", "scenepack", "logoless", "raw", "clips for edit", "for edits", "sakuga"] {
        if title_l.contains(kw) {
            score += 10.0;
        }
    }

    // Priority creator boost
    for creator in &config.priority_creators {
        let cl = creator.to_lowercase();
        if author_l.contains(&cl) || title_l.contains(&cl) {
            score += 12.0;
            break;
        }
    }

    // Mild popularity log boost
    if item.views_or_score > 0 {
        score += (item.views_or_score as f64).log10().min(7.0) * 1.6;
    }

    score
}

pub fn sort_clips(clips: &mut [ClipResult], order: SortOrder) {
    match order {
        SortOrder::Relevance => clips.sort_by(|a, b| {
            b.relevance_score
                .partial_cmp(&a.relevance_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
        SortOrder::QualityDesc => clips.sort_by(|a, b| {
            b.resolution_height
                .unwrap_or(0)
                .cmp(&a.resolution_height.unwrap_or(0))
                .then_with(|| b.fps.unwrap_or(0).cmp(&a.fps.unwrap_or(0)))
                .then_with(|| {
                    b.relevance_score
                        .partial_cmp(&a.relevance_score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        }),
        SortOrder::DirectStreamFirst => clips.sort_by(|a, b| {
            let rank = |c: &ClipResult| -> u8 {
                if c.direct_video_url.is_some() {
                    2
                } else if c.ytdlp_streamable {
                    1
                } else {
                    0
                }
            };
            rank(b).cmp(&rank(a)).then_with(|| {
                b.relevance_score
                    .partial_cmp(&a.relevance_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        }),
        SortOrder::DurationAsc => clips.sort_by(|a, b| {
            let da = a.duration_secs.unwrap_or(f64::MAX);
            let db = b.duration_secs.unwrap_or(f64::MAX);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        }),
        SortOrder::DurationDesc => clips.sort_by(|a, b| {
            let da = a.duration_secs.unwrap_or(-1.0);
            let db = b.duration_secs.unwrap_or(-1.0);
            db.partial_cmp(&da).unwrap_or(std::cmp::Ordering::Equal)
        }),
        SortOrder::PopularityDesc => clips.sort_by(|a, b| b.views_or_score.cmp(&a.views_or_score)),
    }
}
