use std::{cell::Cell, ffi::c_void, fs::File, os::fd::{AsRawFd, FromRawFd, OwnedFd}, sync::Arc};
use glow::HasContext;
use khronos_egl as egl;
use libloading::Library;
use nc_webview::Dmabuf;

type Destroy = unsafe extern "C" fn(*mut c_void);
type ImageTarget = unsafe extern "system" fn(u32, *mut c_void);

struct Native {
    device: *mut c_void,
    create: unsafe extern "C" fn(*mut c_void, u32, u32, u32, *const u64, u32, u32) -> *mut c_void,
    create_any: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32) -> *mut c_void,
    destroy_buffer: Destroy,
    destroy_device: Destroy,
    fd: unsafe extern "C" fn(*mut c_void) -> i32,
    stride: unsafe extern "C" fn(*mut c_void) -> u32,
    modifier: unsafe extern "C" fn(*mut c_void) -> u64,
    planes: unsafe extern "C" fn(*mut c_void) -> i32,
    _file: File,
    _library: Library,
}

impl Native {
    fn new() -> Result<Arc<Self>, String> {
        let file = super::device::native()?;
        unsafe {
            let library = Library::new("libgbm.so.1").map_err(|e| e.to_string())?;
            let create_device = *library.get::<unsafe extern "C" fn(i32) -> *mut c_void>(b"gbm_create_device\0").map_err(|e| e.to_string())?;
            let create = *library.get(b"gbm_bo_create_with_modifiers2\0").map_err(|e| e.to_string())?;
            let create_any = *library.get(b"gbm_bo_create\0").map_err(|e| e.to_string())?;
            let destroy_buffer = *library.get(b"gbm_bo_destroy\0").map_err(|e| e.to_string())?;
            let destroy_device = *library.get(b"gbm_device_destroy\0").map_err(|e| e.to_string())?;
            let fd = *library.get(b"gbm_bo_get_fd\0").map_err(|e| e.to_string())?;
            let stride = *library.get(b"gbm_bo_get_stride\0").map_err(|e| e.to_string())?;
            let modifier = *library.get(b"gbm_bo_get_modifier\0").map_err(|e| e.to_string())?;
            let planes = *library.get(b"gbm_bo_get_plane_count\0").map_err(|e| e.to_string())?;
            let device = create_device(file.as_raw_fd());
            if device.is_null() { return Err("couldn't open the native GBM device".into()); }
            Ok(Arc::new(Self { device, create, create_any, destroy_buffer, destroy_device, fd, stride, modifier, planes, _file: file, _library: library }))
        }
    }
}

impl Drop for Native { fn drop(&mut self) { unsafe { (self.destroy_device)(self.device) }; } }

pub(super) struct Export {
    pub fd: Option<OwnedFd>,
    pub size: [u32; 2],
    pub stride: u32,
    pub modifier: u64,
}

struct Buffer<'a> { bo: *mut c_void, native: &'a Native }
impl Drop for Buffer<'_> { fn drop(&mut self) { unsafe { (self.native.destroy_buffer)(self.bo) }; } }

struct Context {
    api: egl::DynamicInstance<egl::EGL1_5>,
    display: egl::Display,
    context: egl::Context,
    native: Arc<Native>,
}

struct Current<'a>(&'a Context);
impl Drop for Current<'_> {
    fn drop(&mut self) { let _ = self.0.api.make_current(self.0.display, None, None, None); }
}

impl Context {
    fn current(&self) -> Result<Current<'_>, String> {
        self.api.make_current(self.display, None, None, Some(self.context)).map_err(|e| format!("binding EGL context: {e}"))?;
        Ok(Current(self))
    }
}
impl Drop for Context {
    fn drop(&mut self) {
        let _ = self.api.destroy_context(self.display, self.context);
        let _ = self.api.terminate(self.display);
    }
}

struct Objects<'a> {
    context: &'a Context,
    gl: &'a glow::Context,
    images: Vec<egl::Image>,
    textures: Vec<glow::NativeTexture>,
    framebuffers: Vec<glow::NativeFramebuffer>,
}
impl Drop for Objects<'_> {
    fn drop(&mut self) {
        unsafe {
            self.gl.finish();
            for framebuffer in &self.framebuffers { self.gl.delete_framebuffer(*framebuffer); }
            for texture in &self.textures { self.gl.delete_texture(*texture); }
        }
        for image in &self.images { let _ = self.context.api.destroy_image(self.context.display, *image); }
    }
}

pub(super) struct Bridge {
    gl: glow::Context,
    context: Context,
    target: ImageTarget,
    program: glow::NativeProgram,
    vao: glow::NativeVertexArray,
    region: glow::NativeUniformLocation,
    modifiers: bool,
    linear: Cell<bool>,
}

// the context is detached between calls and access is serialized by a mutex
unsafe impl Send for Bridge {}

impl Bridge {
    pub fn new() -> Result<Self, String> {
        let native = Native::new()?;
        let api = unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required() }.map_err(|e| e.to_string())?;
        let display = unsafe { api.get_platform_display(0x31d7, native.device, &[egl::ATTRIB_NONE]) }.map_err(|e| format!("opening GBM EGL display: {e}"))?;
        api.initialize(display).map_err(|e| format!("initializing EGL: {e}"))?;
        let result = (|| {
            api.bind_api(egl::OPENGL_ES_API).map_err(|e| e.to_string())?;
            let config = api.choose_first_config(display, &[egl::RENDERABLE_TYPE, 0x40, egl::RED_SIZE, 8, egl::GREEN_SIZE, 8, egl::BLUE_SIZE, 8, egl::ALPHA_SIZE, 8, egl::NONE])
                .map_err(|e| e.to_string())?.ok_or("no EGL GLES3 configuration")?;
            api.create_context(display, config, None, &[egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE]).map_err(|e| e.to_string())
        })();
        let context = match result {
            Ok(context) => Context { api, display, context, native },
            Err(error) => { let _ = api.terminate(display); return Err(error); }
        };
        let _current = context.current()?;
        let gl = unsafe { glow::Context::from_loader_function(|name| context.api.get_proc_address(name).map_or(std::ptr::null(), |p| p as *const c_void)) };
        let target: ImageTarget = unsafe { std::mem::transmute(context.api.get_proc_address("glEGLImageTargetTexture2DOES").ok_or("GL_OES_EGL_image isn't available")?) };
        let modifiers = context.api.query_string(Some(display), egl::EXTENSIONS).map_err(|e| e.to_string())?.to_bytes().split(|&b| b == b' ').any(|e| e == b"EGL_EXT_image_dma_buf_import_modifiers");
        let program = unsafe { gl.create_program() }?;
        let result = (|| -> Result<_, String> { unsafe {
            for (kind, source) in [
                (glow::VERTEX_SHADER, "#version 300 es\nout vec2 uv;uniform vec4 region;void main(){vec2 p=vec2(float((gl_VertexID<<1)&2),float(gl_VertexID&2));uv=region.xy+p*region.zw;gl_Position=vec4(p*2.0-1.0,0,1);}"),
                (glow::FRAGMENT_SHADER, "#version 300 es\nprecision highp float;in vec2 uv;uniform sampler2D image;out vec4 color;void main(){color=texture(image,uv);}")
            ] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) { let error = gl.get_shader_info_log(shader); gl.delete_shader(shader); return Err(error); }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) { return Err(gl.get_program_info_log(program)); }
            let region = gl.get_uniform_location(program, "region").ok_or("missing copy shader region")?;
            let vao = gl.create_vertex_array()?;
            Ok((region, vao))
        }})();
        let (region, vao) = match result { Ok(value) => value, Err(error) => { unsafe { gl.delete_program(program) }; return Err(error); } };
        drop(_current);
        Ok(Self { gl, context, target, program, vao, region, modifiers, linear: Cell::new(true) })
    }

    fn image(&self, objects: &mut Objects<'_>, size: [u32; 2], fourcc: u32, planes: &[(i32, u64, u32)], modifier: u64) -> Result<glow::NativeTexture, String> {
        let mut attributes = vec![egl::WIDTH as usize, size[0] as usize, egl::HEIGHT as usize, size[1] as usize, 0x3271, fourcc as usize];
        for (i, &(fd, offset, stride)) in planes.iter().enumerate() {
            if offset > i32::MAX as u64 || stride > i32::MAX as u32 { return Err("DMA-BUF layout exceeds EGL attribute limits".into()); }
            let attr = [0x3272usize, 0x3275, 0x3278, 0x3440][i];
            attributes.extend([attr, fd as usize, attr + 1, offset as usize, attr + 2, stride as usize]);
            if modifier != super::MOD_INVALID {
                if !self.modifiers && modifier != 0 { return Err("EGL doesn't support explicit tiled DMA-BUF imports".into()); }
                if self.modifiers { attributes.extend([0x3443 + i * 2, modifier as u32 as usize, 0x3444 + i * 2, (modifier >> 32) as u32 as usize]); }
            }
        }
        attributes.push(egl::ATTRIB_NONE);
        let image = self.context.api.create_image(self.context.display, unsafe { egl::Context::from_ptr(std::ptr::null_mut()) }, 0x3270,
            unsafe { egl::ClientBuffer::from_ptr(std::ptr::null_mut()) }, &attributes).map_err(|e| format!("importing DMA-BUF through EGL: {e}"))?;
        objects.images.push(image);
        unsafe {
            let texture = self.gl.create_texture()?;
            objects.textures.push(texture);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            (self.target)(glow::TEXTURE_2D, image.as_ptr());
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            Ok(texture)
        }
    }

    pub fn copy(&self, frame: &Dmabuf<'_>) -> Result<Export, String> {
        nc_tracy::zone!("WebView EGL copy");
        let _current = self.context.current()?;
        let [x, y, w, h] = frame.visible;
        let native = &self.context.native;
        let format = u32::from_le_bytes(*b"AB24");
        // nvidia's gbm says EINVAL to linear + rendering (linear is import-only there), so let it pick its own tiled layout and pass that modifier along
        let bo = unsafe {
            let linear = if self.linear.get() { (native.create)(native.device, w, h, format, &0, 1, 4) } else { std::ptr::null_mut() };
            if linear.is_null() { self.linear.set(false); (native.create_any)(native.device, w, h, format, 4) } else { linear }
        };
        if bo.is_null() { return Err(format!("allocating a renderable transfer buffer: {}", std::io::Error::last_os_error())); }
        let _buffer = Buffer { bo, native };
        let mut export = Export { fd: None, size: [w, h], stride: unsafe { (native.stride)(bo) }, modifier: unsafe { (native.modifier)(bo) } };
        if export.modifier == super::MOD_INVALID || unsafe { (native.planes)(bo) } != 1 { return Err("GBM didn't provide an explicit single-plane transfer layout".into()); }
        let fd = unsafe { (native.fd)(bo) };
        if fd < 0 { return Err("exporting the transfer DMA-BUF failed".into()); }
        export.fd = Some(unsafe { OwnedFd::from_raw_fd(fd) });
        let mut objects = Objects { context: &self.context, gl: &self.gl, images: vec![], textures: vec![], framebuffers: vec![] };
        let planes: Vec<_> = frame.planes.iter().map(|p| (p.fd.as_raw_fd(), p.offset, p.stride)).collect();
        let source = self.image(&mut objects, frame.coded, u32::from_le_bytes(if frame.bgra { *b"AR24" } else { *b"AB24" }), &planes, frame.modifier)?;
        let dest = self.image(&mut objects, [w, h], u32::from_le_bytes(*b"AB24"), &[(fd, 0, export.stride)], export.modifier)?;
        unsafe {
            let framebuffer = self.gl.create_framebuffer()?;
            objects.framebuffers.push(framebuffer);
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            self.gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(dest), 0);
            if self.gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE { return Err("EGL transfer framebuffer isn't renderable".into()); }
            self.gl.viewport(0, 0, w as i32, h as i32);
            self.gl.disable(glow::BLEND);
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.use_program(Some(self.program));
            self.gl.bind_vertex_array(Some(self.vao));
            self.gl.active_texture(glow::TEXTURE0);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(source));
            self.gl.uniform_4_f32(Some(&self.region), x as f32 / frame.coded[0] as f32, y as f32 / frame.coded[1] as f32, w as f32 / frame.coded[0] as f32, h as f32 / frame.coded[1] as f32);
            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
            self.gl.finish();
            let error = self.gl.get_error();
            if error != glow::NO_ERROR { return Err(format!("EGL DMA-BUF copy failed: GL {error:#x}")); }
        }
        Ok(export)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let Ok(_current) = self.context.current() {
            unsafe { self.gl.delete_program(self.program); self.gl.delete_vertex_array(self.vao); }
        }
    }
}
