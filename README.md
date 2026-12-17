# ClipForge

Ultra-light native Linux search engine and clip aggregator for video editors. Built in **Rust**, **GTK4**, and **libmpv** with a minimal macOS-inspired interface.

Search across **Twixtor clips**, **scenepacks**, **4K raw/logoless footage**, **sakuga**, **sports & athletes**, **actors & cinema**, **cars & bikes**, or **anything** — stream previews with zero full-video downloads, trim exact timestamps over HTTP byte-ranges, and drag-and-drop or insta-copy straight into your editor.

---

### Features

- **Universal Multi-Source Search** — Parallel async queries across YouTube, EditPacks, Sakugabooru, 411 Scenepacks, AnimeClipsRaw, Clip.cafe, PradumnaFX, Dailymotion, PeerTube, Internet Archive, and optional Pexels API.
- **Zero-Download Preview (`libmpv`)** — Embedded OpenGL `libmpv` player streams directly via HTTP Range requests (`16 MiB` capped buffer). Scrub anywhere in a 20-minute 4K pack without downloading it.
- **Byte-Range Timestamp Trimming** — Visual dual-handle `IN` / `OUT` timeline scrubber with frame-step controls (`±1f`) and A-B looping. Fetches only the trimmed slice at full quality (`4K`/`1080p60`).
- **Native Wayland Drag-and-Drop + Insta-Copy** — Grabbed clips appear in a bottom dock and auto-copy to the clipboard (`text/uri-list` + `x-special/gnome-copied-files`) for instant `Ctrl+V` or direct drag-out into Kdenlive, CapCut, DaVinci Resolve, Nautilus, or Discord.
- **Export Presets** — Frame-accurate `MP4 (H.264/AAC)`, instant lossless `-c copy`, and **DaVinci Resolve Linux (`DNxHR HQ + PCM .mov`)**.
- **Rolling Temp Cache** — Automatic LRU disk cap (`4 GB` default) with one-click **Pin** to keep favorite clips permanently.

---

### Dependencies (Linux)

- `gtk4`, `libmpv`, `libepoxy`, `sqlite`
- `ffmpeg`, `yt-dlp`
- Rust toolchain (`cargo`)

**Arch / CachyOS:**

```bash
sudo pacman -S gtk4 mpv libepoxy sqlite ffmpeg yt-dlp rust
```

---

### Install (Linux x86_64)

One-line install (downloads the prebuilt binary + desktop launcher + icon):

```bash
curl -fsSL https://raw.githubusercontent.com/xengoski/clipforge/main/install.sh | bash
```

Or build from source:

```bash
git clone git@github.com:xengoski/clipforge.git
cd clipforge
./install.sh --from-source
```

---

### Shortcuts & Config

| Action | Control |
| --- | --- |
| Focus search | `Ctrl + K` |
| Toggle sidebar | `Ctrl + \` |
| Toggle inspector | `Ctrl + I` |
| Trim selection | Drag timeline handles or click `In` / `Out` |
| Drag into editor | Drag file row from Inspector or `Downloads` |
| Copy file | Click `Copy`, then `Ctrl + V` in editor |

Config lives at `~/.config/clipforge/config.toml` (cache budget, preview resolution cap, enabled providers, optional Pexels API key, and boosted creator channels).

---

### License

MIT
