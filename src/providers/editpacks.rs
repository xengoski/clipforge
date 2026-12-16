use crate::model::{parse_duration_str, ClipKind, ClipResult, SearchQuery};
use reqwest::Client;
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Debug, Deserialize)]
struct EditPackItem {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    page: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    play: Option<String>,
    #[serde(default)]
    thumb: Option<String>,
    #[serde(default)]
    quality: Option<String>,
    #[serde(default)]
    dur: Option<String>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    credit: Option<String>,
    #[serde(default)]
    downloads: Option<u64>,
    #[serde(default)]
    source: Option<String>,
}

pub async fn search(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let url = format!(
        "https://editpacks.org/search?q={}",
        urlencoding::encode(query.text.trim())
    );
    let Ok(resp) = client.get(&url).send().await else {
        return vec![];
    };
    let Ok(html) = resp.text().await else {
        return vec![];
    };

    // Unescape HTML entities & Next.js escaped JSON quotes so we can parse embedded pack objects
    let unescaped = html
        .replace("&quot;", "\"")
        .replace("\\\"", "\"");

    static OBJ_RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = OBJ_RE.get_or_init(|| {
        regex::Regex::new(r#"\{[^{}]*"page":"/i/[^"]+"[^{}]*\}"#).unwrap()
    });

    let mut out = Vec::new();
    for m in re.find_iter(&unescaped) {
        let Ok(item) = serde_json::from_str::<EditPackItem>(m.as_str()) else {
            continue;
        };
        let Some(page) = item.page else { continue };
        let title = item
            .title
            .or(item.name)
            .or_else(|| {
                page.rsplit('/')
                    .next()
                    .map(|slug| slug.replace('-', " "))
            })
            .unwrap_or_else(|| "EditPacks Scenepack".into());

        let full_title = match &item.source {
            Some(src) if !title.to_lowercase().contains(&src.to_lowercase()) => {
                format!("{title} — {src}")
            }
            _ => title,
        };

        let direct_video_url = item.play.and_then(|p| {
            if p.starts_with("http") {
                Some(p)
            } else if p.starts_with('/') {
                Some(format!("https://editpacks.org{p}"))
            } else {
                None
            }
        });

        let height = item.quality.as_deref().and_then(|q| {
            let ql = q.to_lowercase();
            if ql.contains("4k") || ql.contains("2160") {
                Some(2160)
            } else if ql.contains("1440") {
                Some(1440)
            } else if ql.contains("1080") {
                Some(1080)
            } else if ql.contains("720") {
                Some(720)
            } else {
                None
            }
        });

        let kind = match item.kind.as_deref().unwrap_or("") {
            "twixtor" => ClipKind::Twixtor,
            "raw" => ClipKind::RawLogoless,
            _ => ClipKind::Scenepack,
        };

        out.push(ClipResult {
            id: format!("ep_{}", page.replace('/', "_")),
            title: html_escape::decode_html_entities(&full_title).to_string(),
            source_name: "EditPacks".to_string(),
            channel_or_author: item.credit.unwrap_or_else(|| "EditPacks".into()),
            page_url: format!("https://editpacks.org{page}"),
            direct_video_url,
            ytdlp_streamable: false,
            thumbnail_url: item.thumb,
            duration_secs: item.dur.as_deref().and_then(parse_duration_str),
            resolution_height: height,
            fps: None,
            aspect_vertical: None,
            kind,
            views_or_score: item.downloads.unwrap_or(0),
            size_label: item.size,
            tags: vec!["editpacks".into(), "direct-mp4".into()],
            relevance_score: 26.0,
        });

        if out.len() >= 18 {
            break;
        }
    }

    out
}
