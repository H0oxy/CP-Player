//! 64-bit libobs C ABI. Only the versioned prefix through video_render is
//! registered. OBS zero-initializes the remaining fields using the supplied size.
use std::ffi::{c_char, c_void};
pub type P = *mut c_void;
pub type S = *const c_char;
#[repr(C)]
pub struct Info {
    pub id: S,
    pub kind: u32,
    pub flags: u32,
    pub name: unsafe extern "C" fn(P) -> S,
    pub create: unsafe extern "C" fn(P, P) -> P,
    pub destroy: unsafe extern "C" fn(P),
    pub unused: [usize; 9], // width, height, defaults, properties, update, activate, deactivate, show, hide
    pub tick: Option<unsafe extern "C" fn(P, f32)>,
    pub render: Option<unsafe extern "C" fn(P, P)>,
}
#[repr(C)]
pub struct Audio {
    pub data: [*const u8; 8],
    pub frames: u32,
    pub speakers: i32,
    pub format: i32,
    pub rate: u32,
    pub timestamp: u64,
}
#[repr(C)]
pub struct Response {
    pub status: u32,
    pub comment: P,
    pub data: S,
}
#[link(name = "obs-frontend-api", kind = "raw-dylib")]
unsafe extern "C" {
    pub fn obs_frontend_get_current_scene() -> P;
    pub fn obs_frontend_streaming_active() -> bool;
    pub fn obs_frontend_recording_active() -> bool;
}
#[link(name = "obs", kind = "raw-dylib")]
unsafe extern "C" {
    pub fn obs_register_source_s(info: *const Info, size: usize);
    pub fn obs_add_tick_callback(cb: unsafe extern "C" fn(P, f32), data: P);
    pub fn obs_remove_tick_callback(cb: unsafe extern "C" fn(P, f32), data: P);
    pub fn obs_queue_task(kind: i32, cb: unsafe extern "C" fn(P), data: P, wait: bool);
    pub fn obs_source_output_audio(source: P, audio: *const Audio);
    pub fn obs_source_active(source: P) -> bool;
    pub fn obs_source_muted(source: P) -> bool;
    pub fn os_gettime_ns() -> u64;
    pub fn obs_source_get_ref(source: P) -> P;
    pub fn obs_source_release(source: P);
    pub fn obs_source_get_id(source: P) -> S;
    pub fn obs_source_set_name(source: P, name: S);
    pub fn obs_source_get_settings(source: P) -> P;
    pub fn obs_source_get_width(source: P) -> u32;
    pub fn obs_source_get_height(source: P) -> u32;
    pub fn obs_get_source_by_name(name: S) -> P;
    pub fn obs_source_create(id: S, name: S, settings: P, hotkeys: P) -> P;
    pub fn obs_source_create_private(id: S, name: S, settings: P) -> P;
    pub fn obs_source_get_filter_by_name(source: P, name: S) -> P;
    pub fn obs_source_filter_add(source: P, filter: P);
    pub fn obs_source_filter_remove(source: P, filter: P);
    pub fn obs_scene_from_source(source: P) -> P;
    pub fn obs_scene_find_source(scene: P, name: S) -> P;
    pub fn obs_scene_add(scene: P, source: P) -> P;
    pub fn obs_scene_enum_items(scene: P, cb: unsafe extern "C" fn(P, P, P) -> bool, param: P);
    pub fn obs_sceneitem_visible(item: P) -> bool;
    pub fn obs_sceneitem_get_source(item: P) -> P;
    pub fn obs_sceneitem_get_draw_transform(item: P, mat: *mut f32);
    pub fn obs_sceneitem_get_crop(item: P, crop: *mut i32);
    pub fn obs_data_create_from_json(text: S) -> P;
    pub fn obs_data_get_string(data: P, key: S) -> S;
    pub fn obs_data_get_int(data: P, key: S) -> i64;
    pub fn obs_data_release(data: P);
    pub fn obs_get_proc_handler() -> P;
    pub fn proc_handler_call(h: P, name: S, data: P) -> bool;
    pub fn calldata_set_data(data: P, name: S, val: P, len: usize);
    pub fn calldata_get_data(data: P, name: S, val: P, len: usize) -> bool;
    pub fn bfree(p: P);
    pub fn blog(level: i32, fmt: S, ...);
    pub fn obs_enter_graphics();
    pub fn obs_leave_graphics();
    pub fn obs_filter_get_target(source: P) -> P;
    pub fn obs_source_skip_video_filter(source: P);
    pub fn obs_source_process_filter_begin(source: P, fmt: i32, direct: i32) -> bool;
    pub fn obs_source_process_filter_end(source: P, fx: P, w: u32, h: u32);
    pub fn gs_effect_create(src: S, file: S, errors: *mut P) -> P;
    pub fn gs_effect_destroy(fx: P);
    pub fn gs_get_render_target() -> P;
    pub fn gs_texture_get_width(t: P) -> u32;
    pub fn gs_texture_get_height(t: P) -> u32;
    pub fn gs_texture_get_color_format(t: P) -> i32;
    pub fn gs_texture_create(w: u32, h: u32, f: i32, levels: u32, data: P, flags: u32) -> P;
    pub fn gs_texture_destroy(t: P);
    pub fn gs_copy_texture_region(dst: P, x: u32, y: u32, src: P, sx: u32, sy: u32, w: u32, h: u32);
    pub fn gs_matrix_get(mat: *mut f32);
    pub fn gs_effect_get_param_by_name(fx: P, key: S) -> P;
    pub fn gs_effect_set_texture_srgb(param: P, t: P);
    pub fn gs_effect_set_vec2(param: P, vec: *const f32);
}
