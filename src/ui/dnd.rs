use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::path::{Path, PathBuf};

/// Attach native Wayland + X11 Drag-and-Drop OUT (`text/uri-list` + XDG Portal file transfer)
/// so the user can drag a grabbed/trimmed clip straight into CapCut, Kdenlive, DaVinci Resolve,
/// Nautilus, Dolphin, or Discord.
pub fn attach_file_drag_source<W: IsA<gtk4::Widget>>(widget: &W, file_path: PathBuf) {
    let drag = gtk4::DragSource::new();
    drag.set_actions(gdk::DragAction::COPY);
    drag.connect_prepare(move |_src, _x, _y| {
        if !file_path.exists() {
            return None;
        }
        let gfile = gio::File::for_path(&file_path);
        let file_list = gdk::FileList::from_array(&[gfile]);
        let fl_provider = gdk::ContentProvider::for_value(&file_list.to_value());

        let uri = path_to_file_uri(&file_path);
        let uri_bytes = glib::Bytes::from_owned(format!("{uri}\r\n").into_bytes());
        let uri_provider = gdk::ContentProvider::for_bytes("text/uri-list", &uri_bytes);

        Some(gdk::ContentProvider::new_union(&[fl_provider, uri_provider]))
    });
    widget.add_controller(drag);
}

/// Insta-Copy: puts the actual video file on the Wayland/X11 clipboard using
/// `gdk::FileList`, `text/uri-list`, AND `x-special/gnome-copied-files` so `Ctrl+V`
/// pastes the real `.mp4`/`.mov` file straight into editors, browsers, and file managers.
pub fn copy_file_to_clipboard(display: &gdk::Display, path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("Clip file not found on disk".into());
    }
    let gfile = gio::File::for_path(path);
    let file_list = gdk::FileList::from_array(&[gfile]);
    let fl_provider = gdk::ContentProvider::for_value(&file_list.to_value());

    let uri = path_to_file_uri(path);
    let gnome_payload = format!("copy\n{uri}");
    let gnome_provider = gdk::ContentProvider::for_bytes(
        "x-special/gnome-copied-files",
        &glib::Bytes::from_owned(gnome_payload.into_bytes()),
    );
    let uri_provider = gdk::ContentProvider::for_bytes(
        "text/uri-list",
        &glib::Bytes::from_owned(format!("{uri}\r\n").into_bytes()),
    );

    let union = gdk::ContentProvider::new_union(&[fl_provider, gnome_provider, uri_provider]);
    let clipboard = display.clipboard();
    clipboard
        .set_content(Some(&union))
        .map_err(|e| format!("Clipboard copy failed: {e}"))
}

pub fn copy_text_to_clipboard(display: &gdk::Display, text: &str) {
    display.clipboard().set_text(text);
}

fn path_to_file_uri(path: &Path) -> String {
    gio::File::for_path(path).uri().to_string()
}
