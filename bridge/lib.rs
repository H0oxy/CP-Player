//! Native Luma bridge for OBS on Windows x64. No sockets or driver.
#![allow(dead_code)]
mod api;
mod cable;
mod glass;
mod link;
use api::*;
use std::{
    ffi::CStr,
    ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
};

#[repr(align(16))]
struct Matrix([f32; 16]);
static READY: AtomicBool = AtomicBool::new(false);
static TASK: AtomicBool = AtomicBool::new(false);
static LAST: AtomicU32 = AtomicU32::new(0);
static GLASS_OK: AtomicBool = AtomicBool::new(false);
static DIMENSIONS: AtomicU32 = AtomicU32::new(0);
static UPDATED: AtomicU32 = AtomicU32::new(0);
static MIGRATED_PORT: AtomicU32 = AtomicU32::new(0);

#[no_mangle]
pub extern "C" fn obs_module_set_pointer(_: P) {}
#[no_mangle]
pub extern "C" fn obs_module_ver() -> u32 {
    33 << 24
}
#[no_mangle]
pub extern "C" fn obs_module_name() -> S {
    c"Luma Bridge".as_ptr()
}
#[no_mangle]
pub extern "C" fn obs_module_description() -> S {
    c"Luma: Liquid Glass, canvas positioning and direct music output with stream status".as_ptr()
}
#[no_mangle]
pub unsafe extern "C" fn obs_module_load() -> bool {
    if link::get().is_none() {
        return false;
    }
    glass::register();
    cable::register();
    true
}
#[no_mangle]
pub unsafe extern "C" fn obs_module_post_load() {
    // A previous OBS process could have exited during scene publication.
    let l = link::get().unwrap();
    l.seq.fetch_and(!1, SeqCst);
    l.active.store(0, SeqCst);
    l.rendered.store(0, SeqCst);
    l.setup.store(0, SeqCst);
    if let Some(b) = link::broadcast() {
        b.pulse.store(0, SeqCst);
        b.ticket.store(0, SeqCst);
    }
    let ok = glass::test();
    GLASS_OK.store(ok, SeqCst);
    blog(300, c"[Luma] Bridge loaded, shader=%d".as_ptr(), ok as i32);
    READY.store(true, SeqCst);
    obs_add_tick_callback(tick, null_mut());
}
#[no_mangle]
pub unsafe extern "C" fn obs_module_unload() {
    if READY.swap(false, SeqCst) {
        obs_remove_tick_callback(tick, null_mut());
        if let Some(b) = link::broadcast() {
            b.pulse.store(0, SeqCst);
        }
        if let Some(l) = link::get() {
            l.active.store(0, SeqCst);
            l.obs.store(0, SeqCst)
        }
    }
}

// Use the bundled obs-websocket module's in-process API. The only possible
// request is GetVideoSettings. No server, password or client-supplied RPC.
unsafe fn dimensions() -> [f32; 2] {
    if link::now().wrapping_sub(UPDATED.load(SeqCst)) >= 2000 || UPDATED.load(SeqCst) == 0 {
        UPDATED.store(link::now(), SeqCst);
        let mut cd = [0usize; 4];
        let data = cd.as_mut_ptr().cast();
        let mut ws: P = null_mut();
        proc_handler_call(
            obs_get_proc_handler(),
            c"obs_websocket_api_get_ph".as_ptr(),
            data,
        );
        calldata_get_data(
            data,
            c"ph".as_ptr(),
            std::ptr::addr_of_mut!(ws).cast(),
            size_of::<P>(),
        );
        let mut dims = 0;
        if !ws.is_null() {
            for (key, val) in [
                (c"request_type", c"GetVideoSettings"),
                (c"request_data", c"{}"),
            ] {
                calldata_set_data(
                    data,
                    key.as_ptr(),
                    val.as_ptr().cast_mut().cast(),
                    val.to_bytes_with_nul().len(),
                );
            }
            proc_handler_call(ws, c"call_request".as_ptr(), data);
            let mut r: *mut Response = null_mut();
            calldata_get_data(
                data,
                c"response".as_ptr(),
                std::ptr::addr_of_mut!(r).cast(),
                size_of::<P>(),
            );
            if !r.is_null() {
                if (*r).status == 100 && !(*r).data.is_null() {
                    let v = obs_data_create_from_json((*r).data);
                    if !v.is_null() {
                        let w = obs_data_get_int(v, c"baseWidth".as_ptr());
                        let h = obs_data_get_int(v, c"baseHeight".as_ptr());
                        if (1..65536).contains(&w) && (1..65536).contains(&h) {
                            dims = (w as u32) << 16 | h as u32
                        }
                        obs_data_release(v);
                    }
                }
                bfree((*r).comment);
                bfree((*r).data.cast_mut().cast());
                bfree(r.cast());
            }
        }
        bfree(cd[0] as P);
        DIMENSIONS.store(dims, SeqCst);
    }
    let n = DIMENSIONS.load(SeqCst);
    [(n >> 16) as f32, (n & 65535) as f32]
}

struct Scan {
    port: u32,
    dims: [f32; 2],
    slots: [[u32; 7]; 2],
    sources: Vec<(usize, P)>,
    hidden: bool,
}
unsafe extern "C" fn visit(_: P, item: P, data: P) -> bool {
    let scan = &mut *data.cast::<Scan>();
    let src = obs_sceneitem_get_source(item);
    if src.is_null() || CStr::from_ptr(obs_source_get_id(src)) != c"browser_source" {
        return true;
    }
    let settings = obs_source_get_settings(src);
    if settings.is_null() {
        return true;
    }
    let raw = obs_data_get_string(settings, c"url".as_ptr());
    let url = if raw.is_null() {
        String::new()
    } else {
        CStr::from_ptr(raw).to_string_lossy().into_owned()
    };
    obs_data_release(settings);
    let path = url.split(['?', '#']).next().unwrap_or("");
    if !["127.0.0.1", "localhost"]
        .iter()
        .any(|ip| path == format!("http://{ip}:{}/widget", scan.port))
    {
        return true;
    }
    let index = usize::from(url.split(['?', '&', '#']).any(|s| s == "scale=2"));
    if !obs_sceneitem_visible(item) {
        scan.hidden = true;
        return true;
    }
    let slot = &mut scan.slots[index];
    let held = obs_source_get_ref(src);
    if !held.is_null() {
        scan.sources.push((index, held))
    }
    if slot[0] != 0 {
        slot[0] = 2;
        return true;
    }
    slot[0] = 3;
    let mut m = Matrix([0.; 16]);
    obs_sceneitem_get_draw_transform(item, m.0.as_mut_ptr());
    let a = m.0;
    let size = [
        obs_source_get_width(src) as f32,
        obs_source_get_height(src) as f32,
    ];
    let mut fits = true;
    let mut crop = [0i32; 4];
    obs_sceneitem_get_crop(item, crop.as_mut_ptr());
    if a[1].abs() > 0.001 || a[4].abs() > 0.001 {
        return true;
    }
    for i in 0..2 {
        let scale = a[5 * i];
        let canvas = scan.dims[i];
        let len = size[i];
        if scale <= 0. || canvas <= 0. || len <= 0. {
            return true;
        }
        let origin = a[12 + i];
        let extent = scale * len;
        fits &=
            origin.round() >= 0. && origin.round() + extent.round() <= canvas && extent <= 4096.;
        let lo = origin.max(0.);
        let hi = (origin + scale * (len - (crop[i] + crop[i + 2]) as f32)).min(canvas);
        if hi <= lo {
            return true;
        }
        let center = (lo + hi) * 0.5 / canvas;
        let anchor: f32 = if center < 0.35 {
            0.
        } else if center > 0.65 {
            1.
        } else {
            0.5
        };
        slot[1 + i * 3] = (crop[i] as f32 / len + (lo - origin) / scale / len).to_bits();
        slot[2 + i * 3] = ((hi - lo) / scale / len).to_bits();
        slot[3 + i * 3] = anchor.to_bits();
    }
    slot[0] = if fits && crop == [0; 4] { 1 } else { 4 };
    true
}
unsafe fn filter(src: P, enable: bool) {
    let label = c"Luma · Glass".as_ptr();
    let id = c"cp_player_glass".as_ptr();
    let mut f = obs_source_get_filter_by_name(src, label);
    if f.is_null() {
        f = obs_source_get_filter_by_name(src, c"CP Player · Glass".as_ptr());
    }
    if f.is_null() {
        if enable {
            f = obs_source_create_private(id, label, null_mut());
            if !f.is_null() {
                obs_source_filter_add(src, f);
            }
        }
    } else if !enable && CStr::from_ptr(obs_source_get_id(f)) == CStr::from_ptr(id) {
        obs_source_filter_remove(src, f);
    }
    if !f.is_null() {
        obs_source_release(f)
    }
}
// Run on the OBS UI thread once a scene and player are both available.
// Only change the two old defaults, keeping scene items and UUIDs intact.
unsafe fn migrate_names(port: u32) {
    if !(1..=65535).contains(&port)
        || MIGRATED_PORT.load(SeqCst) == port
        || obs_frontend_streaming_active()
        || obs_frontend_recording_active()
    {
        return;
    }
    MIGRATED_PORT.store(port, SeqCst);
    for audio in [true, false] {
        let [ru, en, old] = link::source_names(audio, false);
        let source = obs_get_source_by_name(old.as_ptr());
        if source.is_null() {
            continue;
        }
        let id = CStr::from_ptr(obs_source_get_id(source));
        let ours = if audio {
            id == c"cp_player_cable"
        } else {
            id == c"browser_source" && has_url(source, port)
        };
        if ours
            && [ru, en].iter().all(|name| {
                let existing = obs_get_source_by_name(name.as_ptr());
                if existing.is_null() {
                    return true;
                }
                obs_source_release(existing);
                false
            })
        {
            obs_source_set_name(source, ru.as_ptr());
        }
        obs_source_release(source);
    }
}

unsafe extern "C" fn sync(_: P) {
    if READY.load(SeqCst) {
        let l = link::get().unwrap();
        if let Some(b) = link::broadcast() {
            b.publish(obs_frontend_streaming_active());
        }
        if !link::recent(&l.player) {
            TASK.store(false, SeqCst);
            return;
        }
        let dims = dimensions();
        let mut scan = Scan {
            port: l.port.load(SeqCst),
            dims,
            slots: [[0; 7]; 2],
            sources: Vec::new(),
            hidden: false,
        };
        let live = obs_frontend_get_current_scene();
        if !live.is_null() {
            let scene = obs_scene_from_source(live);
            if !scene.is_null() {
                migrate_names(scan.port);
                obs_scene_enum_items(scene, visit, std::ptr::addr_of_mut!(scan).cast());
                if scan.hidden && scan.sources.is_empty() {
                    scan.slots[0][0] = 5;
                }
                let request = l.setup.swap(0, SeqCst);
                if request != 0 && link::recent(&l.player) {
                    let english = l.result.load(SeqCst) == link::PENDING_EN;
                    let result =
                        if obs_frontend_streaming_active() || obs_frontend_recording_active() {
                            2
                        } else {
                            match request {
                                1 => add_source(scene, None, english),
                                2 if scan.hidden || !scan.sources.is_empty() => 5,
                                2 if (1..=65535).contains(&scan.port) => {
                                    add_source(scene, Some(scan.port), english)
                                }
                                _ => 3,
                            }
                        };
                    l.result.store(result, SeqCst);
                }
            }
            obs_source_release(live);
        }
        let shader = GLASS_OK.load(SeqCst);
        for (i, s) in scan.sources {
            filter(
                s,
                shader && scan.slots[i][0] == 1 && l.glass.load(SeqCst) == 1,
            );
            obs_source_release(s);
        }
        l.seq.fetch_add(1, SeqCst);
        for (dest, src) in l.slots.iter().zip(scan.slots) {
            for (a, b) in dest.iter().zip(src) {
                a.store(b, SeqCst)
            }
        }
        l.api.store((dims[0] > 0.) as u32, SeqCst);
        l.shader.store(shader as u32, SeqCst);
        l.seq.fetch_add(1, SeqCst);
        l.obs.store(link::now(), SeqCst);
    }
    TASK.store(false, SeqCst);
}
unsafe extern "C" fn tick(_: P, _: f32) {
    let now = link::now();
    if now.wrapping_sub(LAST.load(SeqCst)) < 100 {
        return;
    }
    LAST.store(now, SeqCst);
    // Keep the ticket across a player restart, but end it if OBS stopped
    // broadcasting while the player was closed. Recording alone never counts.
    let active = link::broadcast().is_some_and(|b| b.ticket.load(SeqCst) != 0);
    if (active || link::recent(&link::get().unwrap().player)) && !TASK.swap(true, SeqCst) {
        obs_queue_task(0, sync, null_mut(), false);
    }
}

// Only explicit setup requests can add sources. Never overwrite another
// source's URL, visibility, mixer settings or transform.
unsafe fn add_source(scene: P, port: Option<u32>, english: bool) -> u32 {
    let id = if port.is_some() {
        c"browser_source"
    } else {
        c"cp_player_cable"
    };
    // A language or product-name change must not create a second audio input.
    let names = link::source_names(port.is_none(), english);
    let mut label = names[0];
    let mut source = null_mut();
    for candidate in names {
        let existing = obs_get_source_by_name(candidate.as_ptr());
        if existing.is_null() {
            continue;
        }
        if CStr::from_ptr(obs_source_get_id(existing)) == id
            && port.is_none_or(|port| has_url(existing, port))
        {
            label = candidate;
            source = existing;
            break;
        }
        obs_source_release(existing);
        if candidate == names[0] {
            return 4;
        }
    }
    if source.is_null() {
        let settings = if let Some(port) = port {
            let json = std::ffi::CString::new(format!(
                r#"{{"url":"http://127.0.0.1:{port}/widget","width":500,"height":440,"fps":60,"fps_custom":true}}"#
            )).unwrap();
            let settings = obs_data_create_from_json(json.as_ptr());
            if settings.is_null() {
                return 3;
            }
            settings
        } else {
            null_mut()
        };
        source = obs_source_create(id.as_ptr(), label.as_ptr(), settings, null_mut());
        if !settings.is_null() {
            obs_data_release(settings)
        }
        if source.is_null() {
            return 3;
        }
    }
    let ret = if CStr::from_ptr(obs_source_get_id(source)) != id
        || port.is_some_and(|port| !has_url(source, port))
    {
        4
    } else if !obs_scene_find_source(scene, label.as_ptr()).is_null() {
        if port.is_some() {
            5
        } else {
            1
        }
    } else if obs_scene_add(scene, source).is_null() {
        3
    } else {
        1
    };
    obs_source_release(source);
    ret
}

unsafe fn has_url(source: P, port: u32) -> bool {
    let settings = obs_source_get_settings(source);
    if settings.is_null() {
        return false;
    }
    let raw = obs_data_get_string(settings, c"url".as_ptr());
    let ok = !raw.is_null()
        && CStr::from_ptr(raw).to_bytes() == format!("http://127.0.0.1:{port}/widget").as_bytes();
    obs_data_release(settings);
    ok
}
