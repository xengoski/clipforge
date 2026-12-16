use crate::model::{parse_duration_str, Category, ClipResult, SearchQuery};
use crate::providers::infer_clip_metadata;
use reqwest::Client;
use serde_json::Value;

pub async fn search(client: &Client, query: &SearchQuery) -> Vec<ClipResult> {
    let queries = build_youtube_queries(query);
    let mut handles = Vec::new();
    for (idx, q_str) in queries.into_iter().enumerate() {
        let c = client.clone();
        handles.push(tokio::spawn(async move {
            fetch_yt_search(&c, &q_str, idx == 0).await
        }));
    }

    let mut out = Vec::new();
    for h in handles {
        if let Ok(items) = h.await {
            out.extend(items);
        }
    }
    out
}

fn build_youtube_queries(query: &SearchQuery) -> Vec<String> {
    let base = query.text.trim();
    let mut mod_parts: Vec<&str> = Vec::new();
    if query.modifiers.twixtor {
        mod_parts.push("twixtor");
    }
    if query.modifiers.scenepack {
        mod_parts.push("scenepack");
    }
    if query.modifiers.raw_logoless {
        mod_parts.push("logoless raw");
    }
    if query.modifiers.sakuga {
        mod_parts.push("sakuga");
    }
    if query.modifiers.no_subs {
        mod_parts.push("no subtitles raw");
    }
    if query.modifiers.four_k {
        mod_parts.push("4k");
    } else if query.modifiers.hd_1080p {
        mod_parts.push("1080p");
    }
    if query.modifiers.sixty_fps {
        mod_parts.push("60fps");
    }
    if query.modifiers.vertical {
        mod_parts.push("vertical 9:16");
    } else if query.modifiers.widescreen {
        mod_parts.push("16:9 widescreen");
    }

    let suffix = mod_parts.join(" ");
    if !suffix.is_empty() {
        let q1 = format!("{base} {suffix} clips for edit");
        let q2 = format!("{base} {suffix}");
        return vec![q1, q2];
    }

    match query.category {
        Category::Anime => vec![
            format!("{base} twixtor 4k clips"),
            format!("{base} scenepack 1080p raw"),
        ],
        Category::Sports => vec![
            format!("{base} 4k twixtor logoless clips"),
            format!("{base} scenepack 4k raw footage"),
        ],
        Category::ActorsMovies => vec![
            format!("{base} scenepack 4k logoless"),
            format!("{base} twixtor 4k clips for edits"),
        ],
        Category::CarsBikes => vec![
            format!("{base} 4k raw clips for edit rolling shots"),
            format!("{base} 4k twixtor cinematic clips"),
        ],
        Category::Universal => vec![
            format!("{base} 4k twixtor scenepack clips for edits"),
            format!("{base} 4k raw footage logoless"),
        ],
    }
}

async fn fetch_yt_search(client: &Client, q: &str, primary: bool) -> Vec<ClipResult> {
    let url = format!(
        "https://www.youtube.com/results?search_query={}&hl=en&gl=US",
        urlencoding::encode(q)
    );
    let Ok(resp) = client
        .get(&url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
    else {
        return vec![];
    };
    let Ok(html) = resp.text().await else {
        return vec![];
    };

    let Some(json_str) = extract_yt_initial_data(&html) else {
        return vec![];
    };
    let Ok(root) = serde_json::from_str::<Value>(json_str) else {
        return vec![];
    };

    let mut results = Vec::new();
    collect_video_renderers(&root, &mut results, primary);
    results.truncate(16);
    results
}

fn extract_yt_initial_data(html: &str) -> Option<&str> {
    let marker = "var ytInitialData = ";
    let start = html.find(marker)? + marker.len();
    let rest = &html[start..];
    let end = rest.find(";</script>")?;
    Some(&rest[..end])
}

fn collect_video_renderers(val: &Value, out: &mut Vec<ClipResult>, primary: bool) {
    match val {
        Value::Object(map) => {
            if let Some(vr) = map.get("videoRenderer").and_then(|v| v.as_object()) {
                if let Some(clip) = parse_video_renderer(vr, primary) {
                    out.push(clip);
                }
                return;
            }
            for v in map.values() {
                if out.len() >= 24 {
                    return;
                }
                collect_video_renderers(v, out, primary);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                if out.len() >= 24 {
                    return;
                }
                collect_video_renderers(v, out, primary);
            }
        }
        _ => {}
    }
}

fn parse_video_renderer(vr: &serde_json::Map<String, Value>, primary: bool) -> Option<ClipResult> {
    let video_id = vr.get("videoId")?.as_str()?;
    let title = vr
        .get("title")
        .and_then(|t| t.get("runs"))
        .and_then(|r| r.as_array())
        .and_then(|arr| arr.first())
        .and_then(|x| x.get("text"))
        .and_then(|s| s.as_str())?
        .to_string();

    let channel = vr
        .get("ownerText")
        .and_then(|t| t.get("runs"))
        .and_then(|r| r.as_array())
        .and_then(|arr| arr.first())
        .and_then(|x| x.get("text"))
        .and_then(|s| s.as_str())
        .unwrap_or("YouTube")
        .to_string();

    let duration_secs = vr
        .get("lengthText")
        .and_then(|l| l.get("simpleText"))
        .and_then(|s| s.as_str())
        .and_then(parse_duration_str);

    let views = vr
        .get("viewCountText")
        .and_then(|v| v.get("simpleText"))
        .and_then(|s| s.as_str())
        .map(parse_views)
        .unwrap_or(0);

    let mut has_4k_badge = false;
    if let Some(badges) = vr.get("badges").and_then(|b| b.as_array()) {
        for b in badges {
            if let Some(lbl) = b
                .get("metadataBadgeRenderer")
                .and_then(|m| m.get("label"))
                .and_then(|s| s.as_str())
            {
                if lbl.eq_ignore_ascii_case("4K") {
                    has_4k_badge = true;
                }
            }
        }
    }

    let (kind, mut height, fps, vertical) = infer_clip_metadata(&title);
    if has_4k_badge {
        height = Some(2160);
    }

    Some(ClipResult {
        id: format!("yt_{video_id}"),
        title,
        source_name: "YouTube".to_string(),
        channel_or_author: channel,
        page_url: format!("https://www.youtube.com/watch?v={video_id}"),
        direct_video_url: None,
        ytdlp_streamable: true,
        thumbnail_url: Some(format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg")),
        duration_secs,
        resolution_height: height,
        fps,
        aspect_vertical: vertical,
        kind,
        views_or_score: views,
        size_label: None,
        tags: vec!["youtube".into()],
        relevance_score: if primary { 18.0 } else { 12.0 },
    })
}

fn parse_views(s: &str) -> u64 {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse::<u64>().unwrap_or(0)
}
