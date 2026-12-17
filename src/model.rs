use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    Universal,
    Anime,
    Sports,
    ActorsMovies,
    CarsBikes,
}

impl Category {
    pub const ALL: &'static [Category] = &[
        Category::Universal,
        Category::Anime,
        Category::Sports,
        Category::ActorsMovies,
        Category::CarsBikes,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Category::Universal => "All",
            Category::Anime => "Anime",
            Category::Sports => "Sports",
            Category::ActorsMovies => "Cinema",
            Category::CarsBikes => "Automotive",
        }
    }

    pub fn slug(&self) -> &'static str {
        match self {
            Category::Universal => "universal",
            Category::Anime => "anime",
            Category::Sports => "sports",
            Category::ActorsMovies => "actors_movies",
            Category::CarsBikes => "cars_bikes",
        }
    }

    pub fn placeholder(&self) -> &'static str {
        match self {
            Category::Universal => "Search",
            Category::Anime => "Search anime & characters",
            Category::Sports => "Search athletes & sports",
            Category::ActorsMovies => "Search actors & films",
            Category::CarsBikes => "Search cars & motorcycles",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClipKind {
    Twixtor,
    Scenepack,
    RawLogoless,
    Sakuga,
    Scene,
    Stock,
}

impl ClipKind {
    pub fn label(&self) -> &'static str {
        match self {
            ClipKind::Twixtor => "Twixtor",
            ClipKind::Scenepack => "Scenepack",
            ClipKind::RawLogoless => "Raw",
            ClipKind::Sakuga => "Sakuga",
            ClipKind::Scene => "Scene",
            ClipKind::Stock => "Stock",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortOrder {
    Relevance,
    QualityDesc,
    DurationAsc,
    DurationDesc,
    PopularityDesc,
    DirectStreamFirst,
}

impl SortOrder {
    pub const ALL: &'static [SortOrder] = &[
        SortOrder::Relevance,
        SortOrder::QualityDesc,
        SortOrder::DirectStreamFirst,
        SortOrder::DurationAsc,
        SortOrder::DurationDesc,
        SortOrder::PopularityDesc,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            SortOrder::Relevance => "Relevance",
            SortOrder::QualityDesc => "Quality",
            SortOrder::DirectStreamFirst => "Streamable",
            SortOrder::DurationAsc => "Shortest",
            SortOrder::DurationDesc => "Longest",
            SortOrder::PopularityDesc => "Popular",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportCodec {
    Mp4H264,
    LosslessCopy,
    DaVinciDnxhr,
}

impl ExportCodec {
    pub const ALL: &'static [ExportCodec] = &[
        ExportCodec::Mp4H264,
        ExportCodec::LosslessCopy,
        ExportCodec::DaVinciDnxhr,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ExportCodec::Mp4H264 => "MP4 (H.264)",
            ExportCodec::LosslessCopy => "Stream Copy",
            ExportCodec::DaVinciDnxhr => "DaVinci (DNxHR)",
        }
    }

    pub fn extension(&self) -> &'static str {
        match self {
            ExportCodec::Mp4H264 | ExportCodec::LosslessCopy => "mp4",
            ExportCodec::DaVinciDnxhr => "mov",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DurationFilter {
    Any,
    ShortUnder30s,
    Medium30sTo3m,
    PackOver3m,
}

#[allow(dead_code)]
impl DurationFilter {
    pub const ALL: &'static [DurationFilter] = &[
        DurationFilter::Any,
        DurationFilter::ShortUnder30s,
        DurationFilter::Medium30sTo3m,
        DurationFilter::PackOver3m,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            DurationFilter::Any => "Any Length",
            DurationFilter::ShortUnder30s => "Short (<30s)",
            DurationFilter::Medium30sTo3m => "Medium (30s–3m)",
            DurationFilter::PackOver3m => "Packs (3m+)",
        }
    }

    pub fn matches(&self, dur: Option<f64>) -> bool {
        match self {
            DurationFilter::Any => true,
            DurationFilter::ShortUnder30s => dur.map(|d| d <= 30.0).unwrap_or(false),
            DurationFilter::Medium30sTo3m => dur.map(|d| d > 30.0 && d <= 180.0).unwrap_or(false),
            DurationFilter::PackOver3m => dur.map(|d| d > 180.0).unwrap_or(true),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchModifiers {
    pub twixtor: bool,
    pub raw_logoless: bool,
    pub scenepack: bool,
    pub sakuga: bool,
    pub no_subs: bool,
    pub four_k: bool,
    pub hd_1080p: bool,
    pub sixty_fps: bool,
    pub vertical: bool,
    pub widescreen: bool,
}

impl SearchModifiers {
    pub fn any_kind_filter(&self) -> bool {
        self.twixtor || self.raw_logoless || self.scenepack || self.sakuga
    }

    #[allow(dead_code)]
    pub fn any_active(&self) -> bool {
        self.twixtor
            || self.raw_logoless
            || self.scenepack
            || self.sakuga
            || self.no_subs
            || self.four_k
            || self.hd_1080p
            || self.sixty_fps
            || self.vertical
            || self.widescreen
    }
}

#[derive(Debug, Clone)]
pub struct SearchQuery {
    pub text: String,
    pub category: Category,
    pub modifiers: SearchModifiers,
    pub sort: SortOrder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipResult {
    pub id: String,
    pub title: String,
    pub source_name: String,
    pub channel_or_author: String,
    pub page_url: String,
    /// If already a direct HTTP Range-streamable MP4/WEBM URL (Sakugabooru, EditPacks, Archive, etc.)
    pub direct_video_url: Option<String>,
    /// True if yt-dlp can resolve a direct HTTP stream URL for zero-download libmpv streaming + section trimming
    pub ytdlp_streamable: bool,
    pub thumbnail_url: Option<String>,
    pub duration_secs: Option<f64>,
    pub resolution_height: Option<u32>,
    pub fps: Option<u32>,
    pub aspect_vertical: Option<bool>,
    pub kind: ClipKind,
    pub views_or_score: u64,
    pub size_label: Option<String>,
    pub tags: Vec<String>,
    pub relevance_score: f64,
}

impl ClipResult {
    pub fn is_streamable(&self) -> bool {
        self.direct_video_url.is_some() || self.ytdlp_streamable
    }

    pub fn resolution_badge(&self) -> Option<String> {
        self.resolution_height.map(|h| {
            if h >= 2160 {
                "4K".to_string()
            } else if h >= 1440 {
                "1440p".to_string()
            } else if h >= 1080 {
                "1080p".to_string()
            } else if h >= 720 {
                "720p".to_string()
            } else {
                format!("{}p", h)
            }
        })
    }

    pub fn duration_label(&self) -> String {
        match self.duration_secs {
            Some(s) if s > 0.0 => format_timestamp(s),
            _ => "Pack".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedClip {
    pub id: String,
    pub title: String,
    pub source_name: String,
    pub category: String,
    pub file_path: PathBuf,
    pub size_bytes: u64,
    pub start_secs: f64,
    pub end_secs: f64,
    pub pinned: bool,
    pub created_at: i64,
}

pub fn format_timestamp(secs: f64) -> String {
    let clamped = secs.max(0.0);
    let total = clamped.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn format_timestamp_precise(secs: f64) -> String {
    let clamped = secs.max(0.0);
    let total = clamped.floor() as u64;
    let tenths = ((clamped - clamped.floor()) * 10.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{tenths}")
    } else {
        format!("{m:02}:{s:02}.{tenths}")
    }
}

pub fn parse_duration_str(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    match parts.len() {
        2 => {
            let m: f64 = parts[0].parse().ok()?;
            let sec: f64 = parts[1].parse().ok()?;
            Some(m * 60.0 + sec)
        }
        3 => {
            let h: f64 = parts[0].parse().ok()?;
            let m: f64 = parts[1].parse().ok()?;
            let sec: f64 = parts[2].parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + sec)
        }
        _ => None,
    }
}
