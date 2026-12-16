use crate::model::{ClipKind, ClipResult, SearchQuery};
use crate::providers::infer_clip_metadata;
use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;
use std::sync::{Mutex, OnceLock};

// ============================================================================
// 1. AnimeClipsRaw (WP-JSON — Twixtor & Raw Anime Packs)
// ============================================================================
#[derive(Debug, Deserialize)]
struct WpPost {
    id: u64,
    link: String,
    title: WpRendered,
    content: WpRendered,
    #[serde(rename = "_embedded", default)]
    embedded: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct WpRendered {
    rendered: String,
}

pub async fn search_animeclipsraw(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let url = format!(
        "https://animeclipsraw.fr/wp-json/wp/v2/posts?search={}&per_page=10&_embed",
        urlencoding::encode(query.text.trim())
    );
    let Ok(resp) = client.get(&url).send().await else {
        return vec![];
    };
    let Ok(posts) = resp.json::<Vec<WpPost>>().await else {
        return vec![];
    };

    posts
        .into_iter()
        .map(|p| {
            let title = html_escape::decode_html_entities(&p.title.rendered).to_string();
            let thumb = p
                .embedded
                .as_ref()
                .and_then(|e| e.get("wp:featuredmedia"))
                .and_then(|m| m.as_array())
                .and_then(|a| a.first())
                .and_then(|m| m.get("source_url"))
                .and_then(|u| u.as_str())
                .map(|s| s.to_string())
                .or_else(|| extract_first_img(&p.content.rendered));

            let (kind, height, fps, vertical) = infer_clip_metadata(&title);
            ClipResult {
                id: format!("acr_{}", p.id),
                title,
                source_name: "AnimeClipsRaw".to_string(),
                channel_or_author: "Animédia".to_string(),
                page_url: p.link,
                direct_video_url: None,
                ytdlp_streamable: false,
                thumbnail_url: thumb,
                duration_secs: None,
                resolution_height: height.or(Some(1080)),
                fps,
                aspect_vertical: vertical,
                kind,
                views_or_score: 0,
                size_label: Some("Mega/Drive Pack".into()),
                tags: vec!["anime".into(), "twixtor".into()],
                relevance_score: 14.0,
            }
        })
        .collect()
}

fn extract_first_img(html: &str) -> Option<String> {
    static IMG_RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = IMG_RE.get_or_init(|| {
        regex::Regex::new(r#"https://animeclipsraw\.fr/wp-content/uploads/[^"'\s]+\.(?:jpg|jpeg|png|webp)"#).unwrap()
    });
    re.find(html).map(|m| m.as_str().to_string())
}

// ============================================================================
// 2. 411 Scenepacks (scenepacks.com autocomplete API)
// ============================================================================
pub async fn search_scenepacks(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let url = format!(
        "https://scenepacks.com/api/autocomplete?term={}",
        urlencoding::encode(query.text.trim())
    );
    let Ok(resp) = client.get(&url).send().await else {
        return vec![];
    };
    let Ok(arr) = resp.json::<Vec<Value>>().await else {
        return vec![];
    };

    let mut out = Vec::new();
    for (idx, v) in arr.into_iter().enumerate() {
        match v {
            Value::Object(map) => {
                let name = map
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("Character Pack");
                let href = map.get("href").and_then(|x| x.as_str()).unwrap_or("/");
                let img = map
                    .get("image_url")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string());
                let count = map.get("pack_count").and_then(|x| x.as_u64()).unwrap_or(0);
                out.push(ClipResult {
                    id: format!("sp411_obj_{idx}_{href}"),
                    title: format!("{name} — 411 Scenepacks"),
                    source_name: "411Scenepacks".to_string(),
                    channel_or_author: "scenepacks.com".to_string(),
                    page_url: format!("https://scenepacks.com{href}"),
                    direct_video_url: None,
                    ytdlp_streamable: false,
                    thumbnail_url: img,
                    duration_secs: None,
                    resolution_height: Some(2160),
                    fps: None,
                    aspect_vertical: None,
                    kind: ClipKind::Scenepack,
                    views_or_score: count,
                    size_label: if count > 0 {
                        Some(format!("{count} packs"))
                    } else {
                        Some("4K Hub".into())
                    },
                    tags: vec!["scenepack".into()],
                    relevance_score: 14.0,
                });
            }
            Value::String(title) => {
                let page_url = format!(
                    "https://scenepacks.com/?q={}",
                    urlencoding::encode(&title)
                );
                out.push(ClipResult {
                    id: format!("sp411_str_{idx}_{title}"),
                    title: format!("{title} (Scenepack Hub)"),
                    source_name: "411Scenepacks".to_string(),
                    channel_or_author: "scenepacks.com".to_string(),
                    page_url,
                    direct_video_url: None,
                    ytdlp_streamable: false,
                    thumbnail_url: None,
                    duration_secs: None,
                    resolution_height: Some(2160),
                    fps: None,
                    aspect_vertical: None,
                    kind: ClipKind::Scenepack,
                    views_or_score: 0,
                    size_label: Some("4K Hub".into()),
                    tags: vec!["scenepack".into()],
                    relevance_score: 10.0,
                });
            }
            _ => {}
        }
    }
    out
}

// ============================================================================
// 3. Clip.cafe (Movies / TV / Actors scenes)
// ============================================================================
pub async fn search_clipcafe(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let url = format!(
        "https://clip.cafe/s/{}",
        urlencoding::encode(query.text.trim())
    );
    let Ok(resp) = client.get(&url).send().await else {
        return vec![];
    };
    let Ok(html) = resp.text().await else {
        return vec![];
    };

    static PIC_RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = PIC_RE.get_or_init(|| {
        regex::Regex::new(
            r#"data-slug="([^"]+)"\s+data-link="([^"]+)""#,
        )
        .unwrap()
    });

    let mut out = Vec::new();
    for caps in re.captures_iter(&html) {
        let slug = &caps[1];
        let link = &caps[2];
        let movie = link
            .split('/')
            .next()
            .unwrap_or("Movie")
            .replace('-', " ");
        let scene = slug.replace('-', " ");
        out.push(ClipResult {
            id: format!("clipcafe_{slug}"),
            title: format!("{} — {}", capitalize(&scene), capitalize(&movie)),
            source_name: "Clip.cafe".to_string(),
            channel_or_author: capitalize(&movie),
            page_url: format!("https://clip.cafe/{link}"),
            direct_video_url: None,
            ytdlp_streamable: true,
            thumbnail_url: Some(format!("https://clip.cafe/img800/{slug}.jpg")),
            duration_secs: Some(15.0),
            resolution_height: Some(1080),
            fps: Some(24),
            aspect_vertical: Some(false),
            kind: ClipKind::Scene,
            views_or_score: 0,
            size_label: Some("Movie Scene".into()),
            tags: vec!["movie".into(), "actor".into()],
            relevance_score: 14.0,
        });
        if out.len() >= 12 {
            break;
        }
    }
    out
}

// ============================================================================
// 4. PradumnaFX (4K Raw Cars & Bikes Directory — cached once per session)
// ============================================================================
static PRADUMNA_CACHE: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();

pub async fn search_pradumnafx(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let entries = {
        let lock = PRADUMNA_CACHE.get_or_init(|| Mutex::new(Vec::new()));
        let existing = lock.lock().ok().map(|v| v.clone()).unwrap_or_default();
        if !existing.is_empty() {
            existing
        } else {
            let fetched = fetch_pradumna_index(client).await;
            if let Ok(mut guard) = lock.lock() {
                *guard = fetched.clone();
            }
            fetched
        }
    };

    let tokens: Vec<String> = query
        .text
        .to_lowercase()
        .split_whitespace()
        .filter(|t| t.len() >= 2)
        .map(|s| s.to_string())
        .collect();

    let mut out = Vec::new();
    for (slug, url) in entries {
        let title = capitalize(&slug.replace('-', " "));
        let low = title.to_lowercase();
        let matched = tokens.is_empty()
            || tokens.iter().any(|t| low.contains(t))
            || matches!(
                query.text.to_lowercase().as_str(),
                "car" | "cars" | "bike" | "bikes" | "supercar" | "jdm"
            );
        if !matched {
            continue;
        }
        out.push(ClipResult {
            id: format!("pfx_{slug}"),
            title,
            source_name: "PradumnaFX".to_string(),
            channel_or_author: "PradumnaFX 4K Raw".to_string(),
            page_url: url,
            direct_video_url: None,
            ytdlp_streamable: false,
            thumbnail_url: None,
            duration_secs: None,
            resolution_height: Some(2160),
            fps: Some(60),
            aspect_vertical: None,
            kind: ClipKind::RawLogoless,
            views_or_score: 0,
            size_label: Some("4K Raw Pack".into()),
            tags: vec!["cars".into(), "4k".into(), "raw".into()],
            relevance_score: 15.0,
        });
        if out.len() >= 10 {
            break;
        }
    }
    out
}

async fn fetch_pradumna_index(client: &Client) -> Vec<(String, String)> {
    let Ok(resp) = client.get("https://pradumnafx.in/raw-clips/").send().await else {
        return vec![];
    };
    let Ok(html) = resp.text().await else {
        return vec![];
    };
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r#"/raw-clips/([a-z0-9\-]+)"#).unwrap());
    let mut seen = std::collections::HashSet::new();
    let mut list = Vec::new();
    for caps in re.captures_iter(&html) {
        let slug = caps[1].to_string();
        if slug.len() > 4 && seen.insert(slug.clone()) {
            list.push((slug.clone(), format!("https://pradumnafx.in/raw-clips/{slug}/")));
        }
    }
    list
}

// ============================================================================
// 5. Dailymotion JSON API (Sports / Cars / Universal — yt-dlp streamable!)
// ============================================================================
#[derive(Debug, Deserialize)]
struct DmResp {
    #[serde(default)]
    list: Vec<DmVideo>,
}

#[derive(Debug, Deserialize)]
struct DmVideo {
    id: String,
    title: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    thumbnail_480_url: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    views_total: Option<u64>,
}

pub async fn search_dailymotion(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let q = format!("{} 4k edit clips", query.text.trim());
    let url = format!(
        "https://api.dailymotion.com/videos?search={}&fields=id,title,duration,thumbnail_480_url,url,views_total&limit=8",
        urlencoding::encode(&q)
    );
    let Ok(resp) = client.get(&url).send().await else {
        return vec![];
    };
    let Ok(dm) = resp.json::<DmResp>().await else {
        return vec![];
    };

    dm.list
        .into_iter()
        .map(|v| {
            let (kind, height, fps, vertical) = infer_clip_metadata(&v.title);
            ClipResult {
                id: format!("dm_{}", v.id),
                title: v.title,
                source_name: "Dailymotion".to_string(),
                channel_or_author: "Dailymotion".to_string(),
                page_url: v
                    .url
                    .unwrap_or_else(|| format!("https://www.dailymotion.com/video/{}", v.id)),
                direct_video_url: None,
                ytdlp_streamable: true,
                thumbnail_url: v.thumbnail_480_url,
                duration_secs: v.duration,
                resolution_height: height.or(Some(1080)),
                fps,
                aspect_vertical: vertical,
                kind,
                views_or_score: v.views_total.unwrap_or(0),
                size_label: None,
                tags: vec!["dailymotion".into()],
                relevance_score: 10.0,
            }
        })
        .collect()
}

// ============================================================================
// 6. PeerTube SepiaSearch API (Universal Open Video)
// ============================================================================
#[derive(Debug, Deserialize)]
struct PtResp {
    #[serde(default)]
    data: Vec<PtVideo>,
}

#[derive(Debug, Deserialize)]
struct PtVideo {
    uuid: String,
    name: String,
    url: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(rename = "thumbnailUrl", default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    views: Option<u64>,
}

pub async fn search_peertube(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let url = format!(
        "https://sepiasearch.org/api/v1/search/videos?search={}&count=6&sort=-match",
        urlencoding::encode(query.text.trim())
    );
    let Ok(resp) = client.get(&url).send().await else {
        return vec![];
    };
    let Ok(pt) = resp.json::<PtResp>().await else {
        return vec![];
    };

    pt.data
        .into_iter()
        .map(|v| {
            let (kind, height, fps, vertical) = infer_clip_metadata(&v.name);
            ClipResult {
                id: format!("pt_{}", v.uuid),
                title: v.name,
                source_name: "PeerTube".to_string(),
                channel_or_author: "PeerTube".to_string(),
                page_url: v.url,
                direct_video_url: None,
                ytdlp_streamable: true,
                thumbnail_url: v.thumbnail_url,
                duration_secs: v.duration,
                resolution_height: height,
                fps,
                aspect_vertical: vertical,
                kind,
                views_or_score: v.views.unwrap_or(0),
                size_label: None,
                tags: vec!["peertube".into()],
                relevance_score: 8.0,
            }
        })
        .collect()
}

// ============================================================================
// 7. Internet Archive (Classic Cinema, Vintage Motorsports, Universal)
// ============================================================================
pub async fn search_archive(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let q = format!("({}) AND mediatype:movies", query.text.trim());
    let url = format!(
        "https://archive.org/advancedsearch.php?q={}&fl[]=identifier&fl[]=title&fl[]=downloads&rows=6&output=json",
        urlencoding::encode(&q)
    );
    let Ok(resp) = client.get(&url).send().await else {
        return vec![];
    };
    let Ok(v) = resp.json::<Value>().await else {
        return vec![];
    };
    let Some(docs) = v
        .get("response")
        .and_then(|r| r.get("docs"))
        .and_then(|d| d.as_array())
    else {
        return vec![];
    };

    docs.iter()
        .filter_map(|doc| {
            let ident = doc.get("identifier")?.as_str()?;
            let title = doc
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or(ident)
                .to_string();
            let downloads = doc.get("downloads").and_then(|d| d.as_u64()).unwrap_or(0);
            Some(ClipResult {
                id: format!("ia_{ident}"),
                title,
                source_name: "Archive.org".to_string(),
                channel_or_author: "Internet Archive".to_string(),
                page_url: format!("https://archive.org/details/{ident}"),
                direct_video_url: None,
                ytdlp_streamable: true,
                thumbnail_url: Some(format!("https://archive.org/services/img/{ident}")),
                duration_secs: None,
                resolution_height: None,
                fps: None,
                aspect_vertical: None,
                kind: ClipKind::Stock,
                views_or_score: downloads,
                size_label: Some("Archive".into()),
                tags: vec!["archive".into()],
                relevance_score: 7.0,
            })
        })
        .collect()
}

// ============================================================================
// 8. Optional Pexels API (4K Direct MP4 Raw Stock — if API key configured)
// ============================================================================
pub async fn search_pexels(client: &Client, query: &SearchQuery, api_key: &str) -> Vec<ClipResult> {
    let url = format!(
        "https://api.pexels.com/videos/search?query={}&per_page=10",
        urlencoding::encode(query.text.trim())
    );
    let Ok(resp) = client.get(&url).header("Authorization", api_key).send().await else {
        return vec![];
    };
    let Ok(v) = resp.json::<Value>().await else {
        return vec![];
    };
    let Some(videos) = v.get("videos").and_then(|x| x.as_array()) else {
        return vec![];
    };

    videos
        .iter()
        .filter_map(|vid| {
            let id = vid.get("id")?.as_u64()?;
            let page_url = vid.get("url")?.as_str()?.to_string();
            let duration = vid.get("duration").and_then(|d| d.as_f64());
            let thumb = vid.get("image").and_then(|i| i.as_str()).map(|s| s.to_string());
            let author = vid
                .get("user")
                .and_then(|u| u.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("Pexels")
                .to_string();

            // Pick highest-res MP4 file
            let best_file = vid
                .get("video_files")
                .and_then(|f| f.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .filter(|f| f.get("file_type").and_then(|t| t.as_str()) == Some("video/mp4"))
                        .max_by_key(|f| f.get("height").and_then(|h| h.as_u64()).unwrap_or(0))
                });

            let direct_url = best_file
                .and_then(|f| f.get("link"))
                .and_then(|l| l.as_str())
                .map(|s| s.to_string());
            let height = best_file
                .and_then(|f| f.get("height"))
                .and_then(|h| h.as_u64())
                .map(|h| h as u32);
            let width = best_file
                .and_then(|f| f.get("width"))
                .and_then(|w| w.as_u64())
                .map(|w| w as u32);
            let vertical = match (width, height) {
                (Some(w), Some(h)) => Some(h > w),
                _ => None,
            };

            Some(ClipResult {
                id: format!("pexels_{id}"),
                title: format!("{} — 4K Raw Stock ({})", query.text.trim(), author),
                source_name: "Pexels".to_string(),
                channel_or_author: author,
                page_url,
                direct_video_url: direct_url,
                ytdlp_streamable: false,
                thumbnail_url: thumb,
                duration_secs: duration,
                resolution_height: height,
                fps: None,
                aspect_vertical: vertical,
                kind: ClipKind::Stock,
                views_or_score: 0,
                size_label: Some("4K Raw".into()),
                tags: vec!["pexels".into(), "raw".into()],
                relevance_score: 20.0,
            })
        })
        .collect()
}

fn capitalize(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
