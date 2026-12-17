use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::path::{Path, PathBuf};

/// Attach Wayland + X11 Drag-and-Drop OUT backed by a dynamic file path slot
/// (used directly on the 16:9 video preview stage so dragging the preview drops the ready clip!).
pub fn attach_dynamic_file_drag_source<W: IsA<gtk4::Widget>>(
    widget: &W,
    path_slot: std::rc::Rc<std::cell::RefCell<Option<PathBuf>>>,
) {
    let drag = gtk4::DragSource::new();
    drag.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK);

    drag.connect_prepare(move |_src, _x, _y| {
        let path = path_slot.borrow().clone()?;
        build_file_content_provider(&path)
    });

    drag.connect_drag_begin(move |src, _drag| {
        if let Some(w) = src.widget() {
            let paintable = gtk4::WidgetPaintable::new(Some(&w));
            src.set_icon(Some(&paintable), 24, 16);
        }
    });

    widget.add_controller(drag);
}

fn build_file_content_provider(path: &Path) -> Option<gdk::ContentProvider> {
    if !path.exists() {
        return None;
    }
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let uri = gio::File::for_path(&abs).uri().to_string();

    let uri_bytes = glib::Bytes::from_owned(format!("{uri}\r\n").into_bytes());
    let uri_provider = gdk::ContentProvider::for_bytes("text/uri-list", &uri_bytes);

    let gnome_bytes = glib::Bytes::from_owned(format!("copy\n{uri}").into_bytes());
    let gnome_provider =
        gdk::ContentProvider::for_bytes("x-special/gnome-copied-files", &gnome_bytes);

    let plain_bytes = glib::Bytes::from_owned(abs.to_string_lossy().into_owned().into_bytes());
    let plain_provider =
        gdk::ContentProvider::for_bytes("text/plain;charset=utf-8", &plain_bytes);

    let gfile = gio::File::for_path(&abs);
    let file_list = gdk::FileList::from_array(&[gfile]);
    let fl_provider = gdk::ContentProvider::for_value(&file_list.to_value());

    Some(gdk::ContentProvider::new_union(&[
        uri_provider,
        gnome_provider,
        fl_provider,
        plain_provider,
    ]))
}

pub fn attach_file_drag_source<W: IsA<gtk4::Widget>>(widget: &W, file_path: PathBuf) {
    let drag = gtk4::DragSource::new();
    drag.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK);

    drag.connect_prepare(move |_src, _x, _y| build_file_content_provider(&file_path));

    drag.connect_drag_begin(move |src, _drag| {
        if let Some(w) = src.widget() {
            let paintable = gtk4::WidgetPaintable::new(Some(&w));
            src.set_icon(Some(&paintable), 12, 12);
        }
    });

    widget.add_controller(drag);
}

/// Copy a real local video file onto the Wayland/X11 clipboard so `Ctrl+V` pastes
/// the file directly into Concat, Kdenlive, DaVinci Resolve, Nautilus, or browsers.
pub fn copy_file_to_clipboard(display: &gdk::Display, path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("File not found".into());
    }
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let uri = gio::File::for_path(&abs).uri().to_string();

    let uri_provider = gdk::ContentProvider::for_bytes(
        "text/uri-list",
        &glib::Bytes::from_owned(format!("{uri}\r\n").into_bytes()),
    );
    let gnome_provider = gdk::ContentProvider::for_bytes(
        "x-special/gnome-copied-files",
        &glib::Bytes::from_owned(format!("copy\n{uri}").into_bytes()),
    );
    let gfile = gio::File::for_path(&abs);
    let file_list = gdk::FileList::from_array(&[gfile]);
    let fl_provider = gdk::ContentProvider::for_value(&file_list.to_value());

    let union = gdk::ContentProvider::new_union(&[uri_provider, gnome_provider, fl_provider]);
    display
        .clipboard()
        .set_content(Some(&union))
        .map_err(|e| format!("Copy failed: {e}"))
}

#[allow(dead_code)]
pub fn copy_text_to_clipboard(display: &gdk::Display, text: &str) {
    display.clipboard().set_text(text);
}

/// Create a crisp symbolic icon widget aligned cleanly so GTK 4.24 never emits baseline warnings.
pub fn sym_icon(name: &str, px: i32) -> gtk4::Image {
    let img = gtk4::Image::from_icon_name(name);
    img.set_pixel_size(px);
    img.set_valign(gtk4::Align::Center);
    img
}
