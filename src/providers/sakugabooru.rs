use crate::model::{ClipKind, ClipResult, SearchQuery};
use reqwest::Client;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct SakugaPost {
    id: u64,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    file_url: Option<String>,
    #[serde(default)]
    preview_url: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    file_size: Option<u64>,
    #[serde(default)]
    score: Option<i64>,
    #[serde(default)]
    file_ext: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SakugaTag {
    name: String,
    #[serde(default)]
    count: u64,
}

pub async fn search(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let raw = query.text.trim().to_lowercase();
    let snake = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_");

    // Try direct tag lookup first; if empty, resolve best matching tag via tag.json
    let mut posts = fetch_posts(client, &snake).await;
    if posts.is_empty() {
        if let Some(best_tag) = resolve_best_tag(client, &raw).await {
            posts = fetch_posts(client, &best_tag).await;
        }
    }

    posts
        .into_iter()
        .filter(|p| {
            matches!(
                p.file_ext.as_deref(),
                Some("mp4" | "webm" | "mkv")
            ) && p.file_url.is_some()
        })
        .map(|p| {
            let clean_tags: Vec<String> = p
                .tags
                .split_whitespace()
                .take(5)
                .map(|t| t.replace('_', " "))
                .collect();
            let title = if clean_tags.is_empty() {
                format!("Sakugabooru #{}", p.id)
            } else {
                format!("Sakuga #{} — {}", p.id, clean_tags.join(", "))
            };
            let size_label = p.file_size.map(|b| format!("{:.1} MB", b as f64 / 1_048_576.0));
            let vertical = match (p.width, p.height) {
                (Some(w), Some(h)) => Some(h > w),
                _ => None,
            };
            ClipResult {
                id: format!("sakuga_{}", p.id),
                title,
                source_name: "Sakugabooru".to_string(),
                channel_or_author: if p.author.is_empty() {
                    "Sakugabooru".into()
                } else {
                    p.author
                },
                page_url: format!("https://www.sakugabooru.com/post/show/{}", p.id),
                direct_video_url: p.file_url,
                ytdlp_streamable: false,
                thumbnail_url: p.preview_url,
                duration_secs: None,
                resolution_height: p.height,
                fps: Some(24),
                aspect_vertical: vertical,
                kind: ClipKind::Sakuga,
                views_or_score: p.score.unwrap_or(0).max(0) as u64,
                size_label,
                tags: clean_tags,
                relevance_score: 22.0,
            }
        })
        .collect()
}

async fn fetch_posts(client: &Client, tag: &str) -> Vec<SakugaPost> {
    let url = format!(
        "https://www.sakugabooru.com/post.json?tags={}&limit=14",
        urlencoding::encode(tag)
    );
    let Ok(resp) = client.get(&url).send().await else {
        return vec![];
    };
    resp.json::<Vec<SakugaPost>>().await.unwrap_or_default()
}

async fn resolve_best_tag(client: &Client, raw: &str) -> Option<String> {
    let first_word = raw.split_whitespace().next()?;
    let url = format!(
        "https://www.sakugabooru.com/tag.json?name=*{}*&order=count&limit=5",
        urlencoding::encode(first_word)
    );
    let resp = client.get(&url).send().await.ok()?;
    let mut tags = resp.json::<Vec<SakugaTag>>().await.ok()?;
    tags.sort_by(|a, b| b.count.cmp(&a.count));
    tags.into_iter().next().map(|t| t.name)
}
