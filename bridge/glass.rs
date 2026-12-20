use super::*;
use std::ffi::CString;

struct Glass {
    source: P,
    fx: P,
    texture: P,
    size: (u32, u32, i32),
}

unsafe fn compile() -> P {
    let source = CString::new(include_str!("glass.effect")).unwrap();
    let mut err = null_mut();
    let fx = gs_effect_create(source.as_ptr(), c"cp-glass.effect".as_ptr(), &mut err);
    if !err.is_null() {
        blog(200, c"CP Player Bridge: %s".as_ptr(), err);
        bfree(err)
    }
    fx
}

pub unsafe fn test() -> bool {
    obs_enter_graphics();
    let fx = compile();
    if !fx.is_null() {
        gs_effect_destroy(fx)
    }
    obs_leave_graphics();
    !fx.is_null()
}

unsafe extern "C" fn create(_: P, source: P) -> P {
    obs_enter_graphics();
    let fx = compile();
    obs_leave_graphics();
    if fx.is_null() {
        return null_mut();
    }
    Box::into_raw(Box::new(Glass {
        source,
        fx,
        texture: null_mut(),
        size: (0, 0, 0),
    }))
    .cast()
}

unsafe extern "C" fn destroy(data: P) {
    let g = Box::from_raw(data.cast::<Glass>());
    obs_enter_graphics();
    if !g.texture.is_null() {
        gs_texture_destroy(g.texture)
    }
    gs_effect_destroy(g.fx);
    obs_leave_graphics();
}

unsafe extern "C" fn name(_: P) -> S {
    c"CP Player Liquid Glass".as_ptr()
}

unsafe extern "C" fn render(data: P, _: P) {
    let g = &mut *data.cast::<Glass>();
    let l = link::get().unwrap();
    if !link::recent(&l.player) || l.glass.load(SeqCst) == 0 || !g.draw() {
        obs_source_skip_video_filter(g.source);
    } else {
        l.rendered.store(link::now(), SeqCst);
    }
}

impl Glass {
    // At filter entry OBS still has the layers below the browser as the render
    // target. Copy just this quad, on GPU, before the filter redirects rendering.
    unsafe fn draw(&mut self) -> bool {
        let rt = gs_get_render_target();
        let target = obs_filter_get_target(self.source);
        if rt.is_null() || target.is_null() {
            return false;
        }
        let (sw, sh) = (obs_source_get_width(target), obs_source_get_height(target));
        let mut m = Matrix([0.; 16]);
        gs_matrix_get(m.0.as_mut_ptr());
        let a = m.0;
        if a[1].abs() > 0.001 || a[4].abs() > 0.001 || a[0] <= 0. || a[5] <= 0. {
            return false;
        }
        let (x, y) = (a[12].round() as i32, a[13].round() as i32);
        let (w, h) = (
            (sw as f32 * a[0]).round() as u32,
            (sh as f32 * a[5]).round() as u32,
        );
        let fmt = gs_texture_get_color_format(rt);
        if w == 0
            || h == 0
            || x < 0
            || y < 0
            || w > 4096
            || h > 4096
            || x as u32 + w > gs_texture_get_width(rt)
            || y as u32 + h > gs_texture_get_height(rt)
        {
            return false;
        }
        if self.size != (w, h, fmt) || self.texture.is_null() {
            if !self.texture.is_null() {
                gs_texture_destroy(self.texture)
            }
            self.texture = gs_texture_create(w, h, fmt, 1, null_mut(), 0);
            self.size = (w, h, fmt);
        }
        if self.texture.is_null() {
            return false;
        }
        gs_copy_texture_region(self.texture, 0, 0, rt, x as u32, y as u32, w, h);
        if !obs_source_process_filter_begin(self.source, 3, 0) {
            return false;
        }
        let px = [
            if sw >= 950 { 2. } else { 1. } / sw as f32,
            if sw >= 950 { 2. } else { 1. } / sh as f32,
        ];
        gs_effect_set_vec2(
            gs_effect_get_param_by_name(self.fx, c"pixel".as_ptr()),
            px.as_ptr(),
        );
        gs_effect_set_texture_srgb(
            gs_effect_get_param_by_name(self.fx, c"scene".as_ptr()),
            self.texture,
        );
        obs_source_process_filter_end(self.source, self.fx, sw, sh);
        true
    }
}
pub unsafe fn register() {
    let info = Info {
        id: c"cp_player_glass".as_ptr(),
        kind: 1,
        flags: 1,
        name,
        create,
        destroy,
        unused: [0; 9],
        tick: None,
        render: Some(render),
    };
    obs_register_source_s(&info, size_of::<Info>());
}
