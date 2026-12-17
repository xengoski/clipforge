use gtk4::glib;
use gtk4::prelude::*;
use gtk4::GLArea;
use std::cell::RefCell;
use std::ffi::{c_char, c_double, c_int, c_void, CStr, CString};
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

// ============================================================================
// Minimal, zero-bloat FFI bindings to system libmpv.so.2 + libepoxy.so.0
// ============================================================================
#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderParam {
    param_type: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlInitParams {
    get_proc_address: unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;

const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
const GL_VIEWPORT: u32 = 0x0BA2;

#[link(name = "mpv")]
extern "C" {
    fn mpv_create() -> *mut MpvHandle;
    fn mpv_initialize(ctx: *mut MpvHandle) -> c_int;
    fn mpv_terminate_destroy(ctx: *mut MpvHandle);
    fn mpv_set_option_string(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int;
    fn mpv_set_property_string(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int;
    fn mpv_set_property(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int;
    fn mpv_get_property(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int;
    fn mpv_command_async(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        args: *const *const c_char,
    ) -> c_int;
    fn mpv_render_context_create(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut MpvRenderParam,
    ) -> c_int;
    fn mpv_render_context_set_update_callback(
        ctx: *mut MpvRenderContext,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        callback_ctx: *mut c_void,
    );
    fn mpv_render_context_render(
        ctx: *mut MpvRenderContext,
        params: *mut MpvRenderParam,
    ) -> c_int;
    fn mpv_render_context_free(ctx: *mut MpvRenderContext);
}

unsafe extern "C" fn gl_get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return ptr::null_mut();
    }
    // 1. Try eglGetProcAddress first (authoritative on Wayland EGL)
    let egl_name = b"eglGetProcAddress\0";
    let egl_fn_ptr = libc::dlsym(libc::RTLD_DEFAULT, egl_name.as_ptr() as *const c_char);
    if !egl_fn_ptr.is_null() {
        let egl_get_proc: unsafe extern "C" fn(*const c_char) -> *mut c_void =
            std::mem::transmute(egl_fn_ptr);
        let p = egl_get_proc(name);
        if !p.is_null() {
            return p;
        }
    }
    // 2. Fallback to dlsym in process symbol table (libGL / libGLESv2 / libepoxy)
    let sym = libc::dlsym(libc::RTLD_DEFAULT, name);
    if !sym.is_null() {
        return sym;
    }
    ptr::null_mut()
}

unsafe fn query_current_fbo_and_viewport() -> (c_int, c_int, c_int) {
    let fname = b"glGetIntegerv\0";
    let ptr = gl_get_proc_address(ptr::null_mut(), fname.as_ptr() as *const c_char);
    if ptr.is_null() {
        return (0, 0, 0);
    }
    let gl_get_integerv: unsafe extern "C" fn(u32, *mut c_int) = std::mem::transmute(ptr);
    let mut fbo: c_int = 0;
    gl_get_integerv(GL_FRAMEBUFFER_BINDING, &mut fbo);
    let mut vp: [c_int; 4] = [0; 4];
    gl_get_integerv(GL_VIEWPORT, vp.as_mut_ptr());
    (fbo, vp[2], vp[3])
}

struct CallbackBox {
    dirty: Arc<AtomicBool>,
}

unsafe extern "C" fn mpv_update_callback(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let cb = &*(ctx as *const CallbackBox);
    cb.dirty.store(true, Ordering::Release);
}

struct MpvInner {
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    cb_box: *mut CallbackBox,
    dirty: Arc<AtomicBool>,
    pending_load: Option<(String, Option<String>)>,
}

impl MpvInner {
    fn new() -> Self {
        // libmpv requires C numeric locale (GTK overrides locale on init)
        unsafe {
            let c_locale = CString::new("C").unwrap();
            libc::setlocale(libc::LC_NUMERIC, c_locale.as_ptr());
        }

        let handle = unsafe { mpv_create() };
        if !handle.is_null() {
            let opts = [
                ("vo", "libmpv"),
                ("hwdec", "auto-copy"),
                ("keep-open", "yes"),
                ("idle", "yes"),
                ("osc", "no"),
                ("osd-level", "0"),
                ("ytdl", "no"),
                // Ultra-light streaming cache: HTTP Range stream only ~16 MB around playhead!
                ("cache", "yes"),
                ("demuxer-max-bytes", "16MiB"),
                ("demuxer-max-back-bytes", "8MiB"),
                ("demuxer-readahead-secs", "10"),
                ("hr-seek", "yes"),
                ("loop-file", "inf"),
                ("volume", "85"),
            ];
            for (k, v) in opts {
                let ck = CString::new(k).unwrap();
                let cv = CString::new(v).unwrap();
                unsafe {
                    mpv_set_option_string(handle, ck.as_ptr(), cv.as_ptr());
                }
            }
            let rc = unsafe { mpv_initialize(handle) };
            if rc < 0 {
                eprintln!("[clipforge] mpv_initialize failed with code {rc}");
            }
        }

        Self {
            handle,
            render_ctx: ptr::null_mut(),
            cb_box: ptr::null_mut(),
            dirty: Arc::new(AtomicBool::new(false)),
            pending_load: None,
        }
    }

    fn init_gl(&mut self, _area: &GLArea) {
        if self.handle.is_null() || !self.render_ctx.is_null() {
            return;
        }
        let api_type = CString::new("opengl").unwrap();
        let mut gl_init = MpvOpenGlInitParams {
            get_proc_address: gl_get_proc_address,
            get_proc_address_ctx: ptr::null_mut(),
        };
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&mut gl_init as *mut MpvOpenGlInitParams) as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        let mut render_ctx: *mut MpvRenderContext = ptr::null_mut();
        let rc = unsafe {
            mpv_render_context_create(&mut render_ctx, self.handle, params.as_mut_ptr())
        };
        if rc < 0 || render_ctx.is_null() {
            eprintln!("[clipforge] mpv_render_context_create failed: {rc}");
            return;
        }
        self.render_ctx = render_ctx;

        let cb_box = Box::into_raw(Box::new(CallbackBox {
            dirty: self.dirty.clone(),
        }));
        self.cb_box = cb_box;
        unsafe {
            mpv_render_context_set_update_callback(
                self.render_ctx,
                Some(mpv_update_callback),
                cb_box as *mut c_void,
            );
        }

        if let Some((url, audio)) = self.pending_load.take() {
            self.load_media_now(&url, audio.as_deref());
        }
    }

    fn render_gl(&mut self, fallback_w: i32, fallback_h: i32) {
        if self.render_ctx.is_null() {
            return;
        }
        let (fbo_id, vp_w, vp_h) = unsafe { query_current_fbo_and_viewport() };
        let w = if vp_w > 0 { vp_w } else { fallback_w };
        let h = if vp_h > 0 { vp_h } else { fallback_h };
        if w <= 0 || h <= 0 {
            return;
        }
        let mut fbo = MpvOpenGlFbo {
            fbo: fbo_id,
            w,
            h,
            internal_format: 0,
        };
        let mut flip_y: c_int = 1;
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_OPENGL_FBO,
                data: (&mut fbo as *mut MpvOpenGlFbo) as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_FLIP_Y,
                data: (&mut flip_y as *mut c_int) as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        unsafe {
            mpv_render_context_render(self.render_ctx, params.as_mut_ptr());
        }
    }

    fn load_media_now(&mut self, video_url: &str, audio_url: Option<&str>) {
        if self.handle.is_null() {
            return;
        }
        // Reset previous playback & A-B loop cleanly before switching clips
        self.set_prop_str("ab-loop-a", "no");
        self.set_prop_str("ab-loop-b", "no");
        self.command(&["stop"]);
        self.set_prop_str("audio-files", "");
        if let Some(aud) = audio_url {
            self.set_prop_str("audio-files", aud);
        }
        self.command(&["loadfile", video_url, "replace"]);
        self.set_paused(false);
    }

    fn command(&self, args: &[&str]) {
        if self.handle.is_null() {
            return;
        }
        let cstrings: Vec<CString> = args
            .iter()
            .filter_map(|s| CString::new(*s).ok())
            .collect();
        let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        unsafe {
            mpv_command_async(self.handle, 0, ptrs.as_ptr());
        }
    }

    fn set_prop_str(&self, name: &str, val: &str) {
        if self.handle.is_null() {
            return;
        }
        if let (Ok(cn), Ok(cv)) = (CString::new(name), CString::new(val)) {
            unsafe {
                mpv_set_property_string(self.handle, cn.as_ptr(), cv.as_ptr());
            }
        }
    }

    fn set_paused(&self, paused: bool) {
        if self.handle.is_null() {
            return;
        }
        let mut flag: c_int = if paused { 1 } else { 0 };
        if let Ok(cn) = CString::new("pause") {
            unsafe {
                mpv_set_property(
                    self.handle,
                    cn.as_ptr(),
                    MPV_FORMAT_FLAG,
                    (&mut flag as *mut c_int) as *mut c_void,
                );
            }
        }
    }

    fn is_paused(&self) -> bool {
        if self.handle.is_null() {
            return true;
        }
        let mut flag: c_int = 1;
        if let Ok(cn) = CString::new("pause") {
            let rc = unsafe {
                mpv_get_property(
                    self.handle,
                    cn.as_ptr(),
                    MPV_FORMAT_FLAG,
                    (&mut flag as *mut c_int) as *mut c_void,
                )
            };
            if rc >= 0 {
                return flag != 0;
            }
        }
        true
    }

    fn get_double(&self, name: &str) -> Option<f64> {
        if self.handle.is_null() {
            return None;
        }
        let mut val: c_double = 0.0;
        let cn = CString::new(name).ok()?;
        let rc = unsafe {
            mpv_get_property(
                self.handle,
                cn.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut val as *mut c_double) as *mut c_void,
            )
        };
        if rc >= 0 && val.is_finite() {
            Some(val)
        } else {
            None
        }
    }

    fn cleanup_gl(&mut self) {
        if !self.render_ctx.is_null() {
            unsafe {
                mpv_render_context_set_update_callback(self.render_ctx, None, ptr::null_mut());
                mpv_render_context_free(self.render_ctx);
            }
            self.render_ctx = ptr::null_mut();
        }
        if !self.cb_box.is_null() {
            unsafe {
                drop(Box::from_raw(self.cb_box));
            }
            self.cb_box = ptr::null_mut();
        }
    }
}

impl Drop for MpvInner {
    fn drop(&mut self) {
        self.cleanup_gl();
        if !self.handle.is_null() {
            unsafe {
                mpv_terminate_destroy(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

#[derive(Clone)]
pub struct MpvPlayer {
    pub widget: GLArea,
    inner: Rc<RefCell<MpvInner>>,
}

impl MpvPlayer {
    pub fn new() -> Self {
        let gl_area = GLArea::new();
        gl_area.set_auto_render(false);
        gl_area.set_has_depth_buffer(false);
        gl_area.set_has_stencil_buffer(false);
        gl_area.set_hexpand(true);
        gl_area.set_vexpand(true);
        gl_area.set_size_request(280, 158);
        gl_area.add_css_class("mpv-canvas");

        let inner = Rc::new(RefCell::new(MpvInner::new()));

        {
            let inner_ref = inner.clone();
            gl_area.connect_realize(move |area| {
                area.make_current();
                if area.error().is_some() {
                    return;
                }
                inner_ref.borrow_mut().init_gl(area);
            });
        }

        {
            let inner_ref = inner.clone();
            gl_area.connect_render(move |area, _ctx| {
                let scale = area.scale_factor().max(1);
                let w = area.width() * scale;
                let h = area.height() * scale;
                inner_ref.borrow_mut().render_gl(w, h);
                glib::Propagation::Stop
            });
        }

        {
            let inner_ref = inner.clone();
            gl_area.connect_unrealize(move |area| {
                area.make_current();
                inner_ref.borrow_mut().cleanup_gl();
            });
        }

        // Wayland vsync-locked tick callback: only repaints GLArea when libmpv signals a new frame!
        {
            let dirty_flag = inner.borrow().dirty.clone();
            gl_area.add_tick_callback(move |area, _clock| {
                if dirty_flag.swap(false, Ordering::AcqRel) && area.is_realized() {
                    area.queue_render();
                }
                glib::ControlFlow::Continue
            });
        }

        Self {
            widget: gl_area,
            inner,
        }
    }

    pub fn load_stream(&self, video_url: &str, audio_url: Option<&str>) {
        let mut inner = self.inner.borrow_mut();
        if inner.render_ctx.is_null() {
            inner.pending_load = Some((video_url.to_string(), audio_url.map(|s| s.to_string())));
        } else {
            inner.load_media_now(video_url, audio_url);
        }
    }

    pub fn stop(&self) {
        self.inner.borrow().command(&["stop"]);
    }

    pub fn toggle_pause(&self) -> bool {
        let inner = self.inner.borrow();
        let next = !inner.is_paused();
        inner.set_paused(next);
        next
    }

    #[allow(dead_code)]
    pub fn set_paused(&self, paused: bool) {
        self.inner.borrow().set_paused(paused);
    }

    pub fn is_paused(&self) -> bool {
        self.inner.borrow().is_paused()
    }

    pub fn seek_absolute(&self, secs: f64) {
        let s = format!("{:.3}", secs.max(0.0));
        self.inner.borrow().command(&["seek", &s, "absolute", "exact"]);
    }

    pub fn step_frame(&self, forward: bool) {
        if forward {
            self.inner.borrow().command(&["frame-step"]);
        } else {
            self.inner.borrow().command(&["frame-back-step"]);
        }
    }

    pub fn set_ab_loop(&self, start: Option<f64>, end: Option<f64>) {
        let inner = self.inner.borrow();
        match start {
            Some(s) => inner.set_prop_str("ab-loop-a", &format!("{s:.3}")),
            None => inner.set_prop_str("ab-loop-a", "no"),
        }
        match end {
            Some(e) => inner.set_prop_str("ab-loop-b", &format!("{e:.3}")),
            None => inner.set_prop_str("ab-loop-b", "no"),
        }
    }

    pub fn time_pos(&self) -> f64 {
        self.inner.borrow().get_double("time-pos").unwrap_or(0.0)
    }

    pub fn duration(&self) -> Option<f64> {
        self.inner.borrow().get_double("duration")
    }

    pub fn set_muted(&self, muted: bool) {
        self.inner
            .borrow()
            .set_prop_str("mute", if muted { "yes" } else { "no" });
    }
}

#[allow(dead_code)]
fn _cstr_lossy(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr).to_string_lossy().to_string() }
}
