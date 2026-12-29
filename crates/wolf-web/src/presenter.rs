//! Puts the software renderer's frame on the page's `<canvas>`: as a texture
//! drawn by the GPU on a quad ([`WebGl2Presenter`]), or, where WebGL2 is not
//! to be had, copied with the 2D context ([`CanvasPresenter`]). [`Presenter`]
//! picks the first that works.
//!
//! The 2D canvas runs at the game's resolution and the page scales it with
//! CSS. The WebGL2 one runs at the size the page shows it, in device pixels,
//! and draws the frame at the largest whole multiple of its size that fits,
//! centered, with black around it, so that the pixels stay square and sharp
//! on any screen.

use std::cell::Cell;
use std::rc::Rc;

use js_sys::{Float32Array, Object, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    Event, HtmlCanvasElement, WebGl2RenderingContext as Gl, WebGlBuffer, WebGlProgram, WebGlShader,
    WebGlTexture, WebGlUniformLocation,
};
use wolf_render::FrameBuffer;

use crate::canvas::{CanvasPresenter, fill_rgba};

/// Where a picture is drawn in a buffer, in the buffer's pixels from its top
/// left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Letterbox {
    /// Distance from the buffer's left edge, in pixels.
    pub left: u32,
    /// Distance from the buffer's top edge, in pixels.
    pub top: u32,
    /// Width of the picture, in pixels.
    pub width: u32,
    /// Height of the picture, in pixels.
    pub height: u32,
}

/// How a frame is scaled to the buffer it is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScaleMode {
    /// As large as the buffer allows with the frame's proportions kept: the
    /// whole viewport, however it is resized.
    #[default]
    Fit,
    /// Whole multiples of the frame's size only (1x, 2x, 3x), for pixel art
    /// that must stay crisp.
    Integer,
    /// The whole buffer, with the frame's proportions given up.
    Stretch,
}

/// How the frame is sampled when it is drawn larger or smaller than it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilterMode {
    /// Crisp pixels.
    #[default]
    Nearest,
    /// Bilinear smoothing.
    Linear,
    /// Crisp pixels, smoothed only across the seam between two of them. The
    /// 2D canvas cannot draw this and smooths the whole frame.
    SharpBilinear,
}

impl FilterMode {
    /// The `image-rendering` a canvas drawn by the page's CSS takes for this filter.
    pub fn image_rendering(self) -> &'static str {
        match self {
            Self::Nearest => "pixelated",
            Self::Linear | Self::SharpBilinear => "auto",
        }
    }

    /// The GL texture filter for this mode.
    fn gl_filter(self) -> u32 {
        match self {
            Self::Nearest => Gl::NEAREST,
            Self::Linear | Self::SharpBilinear => Gl::LINEAR,
        }
    }
}

impl ScaleMode {
    /// The mode a page's query string (`?scale=integer`) asks for; anything
    /// else is [`Self::Fit`].
    pub fn from_query(query: &str) -> Self {
        Self::asked_for(query).unwrap_or(Self::Fit)
    }

    /// The mode a page's query string asks for (`?scale=integer`, `fit` or
    /// `stretch`); `None` when it asks for none, which leaves the choice to
    /// the player's settings.
    pub fn asked_for(query: &str) -> Option<Self> {
        query
            .trim_start_matches('?')
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .filter(|(key, _)| *key == "scale")
            .find_map(|(_, value)| {
                [
                    ("integer", Self::Integer),
                    ("fit", Self::Fit),
                    ("stretch", Self::Stretch),
                ]
                .into_iter()
                .find_map(|(name, mode)| value.eq_ignore_ascii_case(name).then_some(mode))
            })
    }
}

impl From<wolf_host::ScaleMode> for ScaleMode {
    fn from(mode: wolf_host::ScaleMode) -> Self {
        match mode {
            wolf_host::ScaleMode::AspectFit => Self::Fit,
            wolf_host::ScaleMode::IntegerScale => Self::Integer,
            wolf_host::ScaleMode::Stretch => Self::Stretch,
        }
    }
}

impl From<wolf_host::FilterMode> for FilterMode {
    fn from(mode: wolf_host::FilterMode) -> Self {
        match mode {
            // The presenter draws neither scanlines nor a pixel grid, so those two look like the
            // plain filter nearest to them.
            wolf_host::FilterMode::Nearest | wolf_host::FilterMode::LcdGrid => Self::Nearest,
            wolf_host::FilterMode::Linear | wolf_host::FilterMode::CrtScanlines => Self::Linear,
            wolf_host::FilterMode::SharpBilinear => Self::SharpBilinear,
        }
    }
}

/// The shape (width over height) "Extend Map" draws the map out to for a canvas shown `css`
/// pixels wide and high; none with the setting off or a canvas with no area.
pub fn extend_aspect(extend_map: bool, css: (i32, i32)) -> Option<f32> {
    (extend_map && css.0 > 0 && css.1 > 0).then_some(css.0 as f32 / css.1 as f32)
}

/// Where a `frame` of this many pixels goes in a `buffer` of this many, as
/// [`ScaleMode::Integer`] has it ([`letterbox_with_mode`]).
pub fn letterbox(buffer: (u32, u32), frame: (u32, u32)) -> Option<Letterbox> {
    letterbox_with_mode(buffer, frame, ScaleMode::Integer)
}

/// Where a `frame` of this many pixels goes in a `buffer` of this many,
/// centered. [`ScaleMode::Fit`] scales it by the most the buffer holds;
/// [`ScaleMode::Stretch`] fills it; [`ScaleMode::Integer`] by the largest whole multiple of its size that
/// fits, and, in a buffer smaller than the frame, which cannot hold a whole
/// multiple, shrinks it to fit with its proportions kept. `None` when either
/// has no area.
pub fn letterbox_with_mode(
    buffer: (u32, u32),
    frame: (u32, u32),
    mode: ScaleMode,
) -> Option<Letterbox> {
    let ((bw, bh), (fw, fh)) = (buffer, frame);
    if bw == 0 || bh == 0 || fw == 0 || fh == 0 {
        return None;
    }
    if mode == ScaleMode::Stretch {
        return Some(Letterbox {
            left: 0,
            top: 0,
            width: bw,
            height: bh,
        });
    }
    if mode == ScaleMode::Fit {
        let scale = (f64::from(bw) / f64::from(fw)).min(f64::from(bh) / f64::from(fh));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
        let (width, height) = (scaled(fw).min(bw), scaled(fh).min(bh));
        return Some(Letterbox {
            left: (bw - width) / 2,
            top: (bh - height) / 2,
            width,
            height,
        });
    }
    let whole = (bw / fw).min(bh / fh);
    let (width, height) = if whole >= 1 {
        (fw * whole, fh * whole)
    } else {
        let fit = (f64::from(bw) / f64::from(fw)).min(f64::from(bh) / f64::from(fh));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let shrink = |side: u32| ((f64::from(side) * fit).floor() as u32).max(1);
        (shrink(fw), shrink(fh))
    };
    Some(Letterbox {
        left: (bw - width) / 2,
        top: (bh - height) / 2,
        width,
        height,
    })
}

/// A screen's buffer for a canvas shown `css` pixels wide and high on a
/// display of `pixel_ratio` device pixels to a CSS pixel; at least one pixel.
pub fn buffer_size(css: (i32, i32), pixel_ratio: f64) -> (u32, u32) {
    let ratio = if pixel_ratio.is_finite() && pixel_ratio > 0.0 {
        pixel_ratio
    } else {
        1.0
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let side = |css: i32| ((f64::from(css.max(0)) * ratio).round() as u32).clamp(1, 16_384);
    (side(css.0), side(css.1))
}

const VERTEX_SHADER: &str = "#version 300 es
layout(location = 0) in vec2 a_corner; // (0, 0) the frame's top left, (1, 1) its bottom right
uniform vec4 u_rect;   // where the frame goes: left, top, width, height, in buffer pixels
uniform vec2 u_buffer; // the buffer's size in pixels
out vec2 v_uv;
void main() {
    vec2 pixel = u_rect.xy + a_corner * u_rect.zw;
    gl_Position = vec4(pixel.x / u_buffer.x * 2.0 - 1.0, 1.0 - pixel.y / u_buffer.y * 2.0, 0.0, 1.0);
    v_uv = a_corner;
}
";

const FRAGMENT_SHADER: &str = "#version 300 es
precision highp float;
uniform sampler2D u_frame;
uniform vec4 u_rect; // where the frame goes, as the vertex shader has it
uniform int u_sharp; // 0: the sampler's filter as it is; 1: sharp bilinear
in vec2 v_uv;
out vec4 color;
// The texel's center, moved toward its neighbor only across the seam between them, over one
// screen pixel's width.
vec2 sharp_uv(vec2 uv) {
    vec2 source = vec2(textureSize(u_frame, 0));
    vec2 ratio = u_rect.zw / source;
    float scale = max(1.0, min(ratio.x, ratio.y));
    vec2 q = uv * source - 0.5;
    vec2 base = floor(q);
    vec2 f = q - base;
    vec2 g = clamp((f - 0.5) * scale + 0.5, 0.0, 1.0);
    return (base + 0.5 + g) / source;
}
void main() {
    color = texture(u_frame, u_sharp == 1 ? sharp_uv(v_uv) : v_uv);
}
";

/// Why a WebGL2 presenter could not be made.
fn failure(what: &str) -> JsValue {
    JsValue::from_str(&format!("WebGL2: {what}"))
}

fn compile(gl: &Gl, kind: u32, source: &str) -> Result<WebGlShader, JsValue> {
    let shader = gl.create_shader(kind).ok_or_else(|| failure("no shader"))?;
    gl.shader_source(&shader, source);
    gl.compile_shader(&shader);
    if gl
        .get_shader_parameter(&shader, Gl::COMPILE_STATUS)
        .as_bool()
        .unwrap_or(false)
    {
        return Ok(shader);
    }
    let log = gl.get_shader_info_log(&shader).unwrap_or_default();
    gl.delete_shader(Some(&shader));
    Err(failure(&format!("shader: {log}")))
}

fn link(gl: &Gl) -> Result<WebGlProgram, JsValue> {
    let vertex = compile(gl, Gl::VERTEX_SHADER, VERTEX_SHADER)?;
    let fragment = compile(gl, Gl::FRAGMENT_SHADER, FRAGMENT_SHADER)?;
    let program = gl.create_program().ok_or_else(|| failure("no program"))?;
    gl.attach_shader(&program, &vertex);
    gl.attach_shader(&program, &fragment);
    gl.link_program(&program);
    // The program keeps what it linked.
    gl.delete_shader(Some(&vertex));
    gl.delete_shader(Some(&fragment));
    if gl
        .get_program_parameter(&program, Gl::LINK_STATUS)
        .as_bool()
        .unwrap_or(false)
    {
        return Ok(program);
    }
    let log = gl.get_program_info_log(&program).unwrap_or_default();
    gl.delete_program(Some(&program));
    Err(failure(&format!("program: {log}")))
}

/// A texture of `width` x `height` RGBA pixels, sampled as `filter` says.
fn texture(gl: &Gl, width: u32, height: u32, filter: FilterMode) -> Result<WebGlTexture, JsValue> {
    let texture = gl.create_texture().ok_or_else(|| failure("no texture"))?;
    gl.bind_texture(Gl::TEXTURE_2D, Some(&texture));
    gl.tex_storage_2d(
        Gl::TEXTURE_2D,
        1,
        Gl::RGBA8,
        i32::try_from(width).unwrap_or(i32::MAX),
        i32::try_from(height).unwrap_or(i32::MAX),
    );
    for (name, value) in [
        (Gl::TEXTURE_MIN_FILTER, filter.gl_filter()),
        (Gl::TEXTURE_MAG_FILTER, filter.gl_filter()),
        (Gl::TEXTURE_WRAP_S, Gl::CLAMP_TO_EDGE),
        (Gl::TEXTURE_WRAP_T, Gl::CLAMP_TO_EDGE),
    ] {
        gl.tex_parameteri(Gl::TEXTURE_2D, name, i32::try_from(value).unwrap_or(0));
    }
    Ok(texture)
}

/// What a context holds for drawing; lost with the context.
struct Resources {
    gl: Gl,
    program: WebGlProgram,
    corners: WebGlBuffer,
    texture: WebGlTexture,
    /// The frame's size, which the texture was made for.
    frame: (u32, u32),
    /// How the texture is sampled.
    filter: FilterMode,
    rect: WebGlUniformLocation,
    buffer: WebGlUniformLocation,
    sampler: WebGlUniformLocation,
    sharp: WebGlUniformLocation,
}

impl Resources {
    fn new(gl: &Gl, frame: (u32, u32), filter: FilterMode) -> Result<Self, JsValue> {
        let program = link(gl)?;
        let location = |name: &str| {
            gl.get_uniform_location(&program, name)
                .ok_or_else(|| failure(&format!("no uniform {name}")))
        };
        let (rect, buffer, sampler, sharp) = (
            location("u_rect")?,
            location("u_buffer")?,
            location("u_frame")?,
            location("u_sharp")?,
        );
        let corners = gl.create_buffer().ok_or_else(|| failure("no buffer"))?;
        gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&corners));
        let quad: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        gl.buffer_data_with_array_buffer_view(
            Gl::ARRAY_BUFFER,
            &Float32Array::from(quad.as_slice()),
            Gl::STATIC_DRAW,
        );
        Ok(Self {
            gl: gl.clone(),
            program,
            corners,
            texture: texture(gl, frame.0, frame.1, filter)?,
            frame,
            filter,
            rect,
            buffer,
            sampler,
            sharp,
        })
    }

    /// Makes the texture hold frames of another size.
    fn resize(&mut self, frame: (u32, u32)) -> Result<(), JsValue> {
        let texture = texture(&self.gl, frame.0, frame.1, self.filter)?;
        self.gl.delete_texture(Some(&self.texture));
        self.texture = texture;
        self.frame = frame;
        Ok(())
    }

    /// Makes the texture sampled as `filter` says.
    fn set_filter(&mut self, filter: FilterMode) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.gl.bind_texture(Gl::TEXTURE_2D, Some(&self.texture));
        for name in [Gl::TEXTURE_MIN_FILTER, Gl::TEXTURE_MAG_FILTER] {
            self.gl.tex_parameteri(
                Gl::TEXTURE_2D,
                name,
                i32::try_from(filter.gl_filter()).unwrap_or(0),
            );
        }
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        self.gl.delete_texture(Some(&self.texture));
        self.gl.delete_buffer(Some(&self.corners));
        self.gl.delete_program(Some(&self.program));
    }
}

/// The scale mode the page's address asks for (`?scale=integer`), if it does.
fn query_scale_mode() -> Option<ScaleMode> {
    web_sys::window()
        .and_then(|window| window.location().search().ok())
        .and_then(|query| ScaleMode::asked_for(&query))
}

/// Whether the page's address asks for every frame to be presented (`?present_all=1`), also one
/// identical to the frame on screen: the desktop's `EASYWOLF_PRESENT_ALL=1`.
pub fn presents_every_frame(query: &str) -> bool {
    query
        .trim_start_matches('?')
        .split('&')
        .any(|pair| pair == "present_all=1")
}

/// The frame as a texture on a quad of a WebGL2 context, which gets the
/// context's own pixels, at the display's resolution.
pub struct WebGl2Presenter {
    canvas: HtmlCanvasElement,
    gl: Gl,
    /// `None` after the context was lost, until it is rebuilt.
    resources: Option<Resources>,
    /// The frame as RGBA bytes, kept between frames to avoid reallocating.
    rgba: Vec<u8>,
    /// The frame generation and size the texture holds, when the engine numbered it: the same
    /// frame offered again (a 120 Hz display of a still scene) is not converted and uploaded again.
    uploaded: Option<(u64, (u32, u32))>,
    /// Where the frame went at the last [`Self::present`], and the buffer
    /// that was.
    last: Option<(Letterbox, (u32, u32))>,
    scale: ScaleMode,
    /// The scale mode the page's address asked for, which the settings do not change.
    query_scale: Option<ScaleMode>,
    filter: FilterMode,
    lost: Rc<Cell<bool>>,
    /// The context came back since [`Self::take_restored`] last asked.
    restored: bool,
    on_lost: Closure<dyn FnMut(Event)>,
}

impl WebGl2Presenter {
    /// Takes the WebGL2 context of `canvas` for frames of `frame` pixels.
    ///
    /// # Errors
    ///
    /// The browser has no WebGL2, refuses a context, or cannot build what it
    /// draws with. A canvas that was given a context stays that context's:
    /// see [`Presenter::new`].
    pub fn new(canvas: HtmlCanvasElement, frame: (u32, u32)) -> Result<Self, JsValue> {
        let options = Object::new();
        for (name, value) in [
            ("alpha", false),
            ("antialias", false),
            ("depth", false),
            ("stencil", false),
            ("preserveDrawingBuffer", false),
        ] {
            Reflect::set(&options, &name.into(), &value.into())?;
        }
        let gl: Gl = canvas
            .get_context_with_context_options("webgl2", &options)?
            .ok_or_else(|| failure("no context"))?
            .dyn_into()
            .map_err(|_| failure("not a WebGL2 context"))?;
        let resources = Resources::new(&gl, frame, FilterMode::default())?;
        // A context taken away (a phone backgrounding the page) is given
        // back only to a page that agrees to it.
        let lost = Rc::new(Cell::new(false));
        let flag = lost.clone();
        let on_lost = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            event.prevent_default();
            flag.set(true);
        });
        canvas.add_event_listener_with_callback(
            "webglcontextlost",
            on_lost.as_ref().unchecked_ref(),
        )?;
        Ok(Self {
            canvas,
            gl,
            resources: Some(resources),
            rgba: Vec::new(),
            uploaded: None,
            last: None,
            scale: query_scale_mode().unwrap_or_default(),
            query_scale: query_scale_mode(),
            filter: FilterMode::default(),
            lost,
            restored: false,
            on_lost,
        })
    }

    /// Returns the canvas element drawn on.
    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.canvas
    }

    /// Sets how the frame is scaled and sampled from the next [`Self::present`] on. A scale the
    /// page's address asked for (`?scale=`) wins over the player's.
    pub fn set_display(&mut self, scale: ScaleMode, filter: FilterMode) {
        self.scale = self.query_scale.unwrap_or(scale);
        self.filter = filter;
        if let Some(resources) = &mut self.resources {
            resources.set_filter(filter);
        }
    }

    /// The scale mode in force.
    pub fn scale_mode(&self) -> ScaleMode {
        self.scale
    }

    /// Whether a lost context is back and nothing has been drawn on it since.
    pub fn awaits_repaint(&self) -> bool {
        self.lost.get() && !self.gl.is_context_lost()
    }

    /// Whether a lost context came back since this was last asked.
    pub fn take_restored(&mut self) -> bool {
        std::mem::take(&mut self.restored)
    }

    /// Where the frame went in the canvas's buffer at the last
    /// [`Self::present`], and that buffer's size.
    pub fn last_layout(&self) -> Option<(Letterbox, (u32, u32))> {
        self.last
    }

    /// Makes the canvas's buffer as large as it is shown, in device pixels.
    fn fit_buffer(&self) -> (u32, u32) {
        let ratio = web_sys::window().map_or(1.0, |window| window.device_pixel_ratio());
        let wanted = buffer_size(
            (self.canvas.client_width(), self.canvas.client_height()),
            ratio,
        );
        // A canvas that is not laid out (hidden) keeps the buffer it has.
        let shown = self.canvas.client_width() > 0 && self.canvas.client_height() > 0;
        let have = (self.canvas.width(), self.canvas.height());
        if shown && have != wanted {
            self.canvas.set_width(wanted.0);
            self.canvas.set_height(wanted.1);
            return wanted;
        }
        have
    }

    /// Draws `frame` in the middle of the canvas, as large as the scale mode
    /// ([`ScaleMode`]) allows.
    ///
    /// # Errors
    ///
    /// The context cannot be made to draw: its resources cannot be rebuilt
    /// after a loss, or the texture upload is refused.
    pub fn present(&mut self, frame: &FrameBuffer) -> Result<(), JsValue> {
        self.present_generation(frame, None)
    }

    /// [`Self::present`] for a frame the engine numbered: a `generation` that is the one already
    /// in the texture (at the same size) skips the conversion and the upload, and only draws the
    /// texture again.
    ///
    /// # Errors
    ///
    /// As [`Self::present`].
    pub fn present_generation(
        &mut self,
        frame: &FrameBuffer,
        generation: Option<u64>,
    ) -> Result<(), JsValue> {
        if self.lost.get() {
            if self.gl.is_context_lost() {
                return Ok(());
            }
            // Restored: what it held is gone.
            self.resources = None;
            self.uploaded = None;
            self.lost.set(false);
            self.restored = true;
        }
        let size = (frame.width, frame.height);
        let resources = match self.resources.take() {
            Some(mut resources) => {
                if resources.frame != size {
                    resources.resize(size)?;
                    self.uploaded = None;
                }
                resources
            }
            None => {
                self.uploaded = None;
                Resources::new(&self.gl, size, self.filter)?
            }
        };
        let outcome = self.draw(
            &resources,
            frame,
            generation.map(|generation| (generation, size)),
        );
        self.resources = Some(resources);
        outcome
    }

    fn draw(
        &mut self,
        resources: &Resources,
        frame: &FrameBuffer,
        stamp: Option<(u64, (u32, u32))>,
    ) -> Result<(), JsValue> {
        let gl = &self.gl;
        let buffer = self.fit_buffer();
        let (width, height) = (frame.width, frame.height);
        gl.bind_texture(Gl::TEXTURE_2D, Some(&resources.texture));
        if stamp.is_none() || stamp != self.uploaded {
            fill_rgba(frame, &mut self.rgba);
            gl.tex_sub_image_2d_with_i32_and_i32_and_u32_and_type_and_opt_u8_array(
                Gl::TEXTURE_2D,
                0,
                0,
                0,
                i32::try_from(width).unwrap_or(i32::MAX),
                i32::try_from(height).unwrap_or(i32::MAX),
                Gl::RGBA,
                Gl::UNSIGNED_BYTE,
                Some(&self.rgba),
            )?;
            self.uploaded = stamp;
        }
        gl.viewport(
            0,
            0,
            i32::try_from(buffer.0).unwrap_or(i32::MAX),
            i32::try_from(buffer.1).unwrap_or(i32::MAX),
        );
        gl.clear_color(0.0, 0.0, 0.0, 1.0);
        gl.clear(Gl::COLOR_BUFFER_BIT);
        let Some(layout) = letterbox_with_mode(buffer, (width, height), self.scale) else {
            self.last = None;
            return Ok(());
        };
        gl.use_program(Some(&resources.program));
        gl.active_texture(Gl::TEXTURE0);
        gl.uniform1i(Some(&resources.sampler), 0);
        gl.uniform1i(
            Some(&resources.sharp),
            i32::from(resources.filter == FilterMode::SharpBilinear),
        );
        gl.uniform4f(
            Some(&resources.rect),
            layout.left as f32,
            layout.top as f32,
            layout.width as f32,
            layout.height as f32,
        );
        gl.uniform2f(Some(&resources.buffer), buffer.0 as f32, buffer.1 as f32);
        gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&resources.corners));
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_with_i32(0, 2, Gl::FLOAT, false, 0, 0);
        gl.draw_arrays(Gl::TRIANGLE_STRIP, 0, 4);
        self.last = Some((layout, buffer));
        Ok(())
    }
}

impl Drop for WebGl2Presenter {
    fn drop(&mut self) {
        let _ = self.canvas.remove_event_listener_with_callback(
            "webglcontextlost",
            self.on_lost.as_ref().unchecked_ref(),
        );
    }
}

/// How the frame reaches the screen.
pub enum Presenter {
    /// Draws through WebGL 2.
    Gl(Box<WebGl2Presenter>),
    /// Draws through the 2D canvas context.
    Canvas(CanvasPresenter),
}

impl Presenter {
    /// Presents on `canvas` through WebGL2, else through its 2D context.
    /// A canvas that WebGL2 took a context from cannot give out a 2D one, so
    /// when WebGL2 fails past that point (a driver that cannot compile the
    /// shaders) the canvas is replaced by a copy of itself.
    ///
    /// # Errors
    ///
    /// Neither WebGL2 nor the 2D context can be had.
    pub fn new(canvas: HtmlCanvasElement, width: u32, height: u32) -> Result<Self, JsValue> {
        let reason = match WebGl2Presenter::new(canvas.clone(), (width, height)) {
            Ok(presenter) => return Ok(Self::Gl(Box::new(presenter))),
            Err(reason) => reason,
        };
        log::info!("drawing with the 2D canvas: {reason:?}");
        match CanvasPresenter::new(canvas.clone(), width, height) {
            Ok(presenter) => Ok(Self::Canvas(presenter)),
            Err(_) => {
                let fresh: HtmlCanvasElement = canvas.clone_node_with_deep(false)?.dyn_into()?;
                canvas.replace_with_with_node_1(&fresh)?;
                Ok(Self::Canvas(CanvasPresenter::new(fresh, width, height)?))
            }
        }
    }

    /// Returns the canvas element drawn on, whichever backend is active.
    pub fn canvas(&self) -> &HtmlCanvasElement {
        match self {
            Self::Gl(presenter) => presenter.canvas(),
            Self::Canvas(presenter) => presenter.canvas(),
        }
    }

    /// Sets how the frame is scaled and sampled. The 2D canvas is scaled by the page's CSS to
    /// the box it has, which is its whole box, so only the sampling applies there.
    pub fn set_display(&mut self, scale: ScaleMode, filter: FilterMode) {
        match self {
            Self::Gl(presenter) => presenter.set_display(scale, filter),
            Self::Canvas(presenter) => presenter.set_display(filter),
        }
    }

    /// Whether a lost graphics context is back and still blank
    /// ([`WebGl2Presenter::awaits_repaint`]).
    pub fn awaits_repaint(&self) -> bool {
        match self {
            Self::Gl(presenter) => presenter.awaits_repaint(),
            Self::Canvas(_) => false,
        }
    }

    /// Whether a lost graphics context came back since this was last asked
    /// ([`WebGl2Presenter::take_restored`]); a 2D canvas loses none.
    pub fn take_restored(&mut self) -> bool {
        match self {
            Self::Gl(presenter) => presenter.take_restored(),
            Self::Canvas(_) => false,
        }
    }

    /// Whether the GPU draws the frame.
    pub fn is_hardware(&self) -> bool {
        matches!(self, Self::Gl(_))
    }

    /// Draws `frame`.
    ///
    /// # Errors
    ///
    /// As [`WebGl2Presenter::present`] and [`CanvasPresenter::present`].
    pub fn present(&mut self, frame: &FrameBuffer) -> Result<(), JsValue> {
        match self {
            Self::Gl(presenter) => presenter.present(frame),
            Self::Canvas(presenter) => presenter.present(frame),
        }
    }

    /// [`Self::present`] for a frame the engine numbered: the WebGL2 path keeps the texture when
    /// `generation` is the one it already holds.
    ///
    /// # Errors
    ///
    /// As [`Self::present`].
    pub fn present_generation(
        &mut self,
        frame: &FrameBuffer,
        generation: u64,
    ) -> Result<(), JsValue> {
        match self {
            Self::Gl(presenter) => presenter.present_generation(frame, Some(generation)),
            Self::Canvas(presenter) => presenter.present(frame),
        }
    }

    /// Where the game is drawn on the page, as `(left, top, width, height)`
    /// in CSS pixels: the canvas's own box, or, when the frame sits inside
    /// the GPU's buffer with black around it, the part it covers.
    pub fn view_rect(&self) -> (f64, f64, f64, f64) {
        let rect = self.canvas().get_bounding_client_rect();
        let whole = (rect.left(), rect.top(), rect.width(), rect.height());
        let Self::Gl(presenter) = self else {
            return whole;
        };
        let Some((layout, (bw, bh))) = presenter.last_layout() else {
            return whole;
        };
        let (across, down) = (rect.width() / f64::from(bw), rect.height() / f64::from(bh));
        (
            rect.left() + f64::from(layout.left) * across,
            rect.top() + f64::from(layout.top) * down,
            f64::from(layout.width) * across,
            f64::from(layout.height) * down,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn placed(left: u32, top: u32, width: u32, height: u32) -> Option<Letterbox> {
        Some(Letterbox {
            left,
            top,
            width,
            height,
        })
    }

    #[test]
    fn a_frame_is_drawn_at_the_largest_whole_multiple_that_fits() {
        // 320x240 in 1000x700: 3x (960x720) does not fit the height, 2x does.
        assert_eq!(
            letterbox((1000, 700), (320, 240)),
            placed(180, 110, 640, 480)
        );
        // 1920x1080 holds 640x480 only once (the height is 1080 / 480 = 2).
        assert_eq!(
            letterbox((1920, 1080), (640, 480)),
            placed(320, 60, 1280, 960)
        );
        // A buffer that is exactly the frame.
        assert_eq!(letterbox((320, 240), (320, 240)), placed(0, 0, 320, 240));
    }

    #[test]
    fn the_margin_is_split_evenly_with_the_odd_pixel_after() {
        assert_eq!(letterbox((641, 481), (320, 240)), placed(0, 0, 640, 480));
        assert_eq!(letterbox((643, 485), (320, 240)), placed(1, 2, 640, 480));
    }

    #[test]
    fn a_buffer_smaller_than_the_frame_shows_it_whole_with_its_proportions() {
        // Half the width, so half the size.
        assert_eq!(letterbox((160, 200), (320, 240)), placed(0, 40, 160, 120));
        let tiny = letterbox((1, 1), (320, 240)).expect("a pixel");
        assert!(tiny.width >= 1 && tiny.height >= 1);
    }

    #[test]
    fn nothing_is_drawn_where_there_is_no_area() {
        assert_eq!(letterbox((0, 100), (320, 240)), None);
        assert_eq!(letterbox((100, 100), (0, 240)), None);
    }

    #[test]
    fn fit_fills_the_buffer_where_whole_multiples_would_drop_a_size() {
        // A 640x480 game in 1920x950 (DevTools docked below): the integer mode
        // falls back to 1x, the fit mode scales continuously by 950 / 480.
        assert_eq!(
            letterbox_with_mode((1920, 950), (640, 480), ScaleMode::Integer),
            placed(640, 235, 640, 480)
        );
        assert_eq!(
            letterbox_with_mode((1920, 950), (640, 480), ScaleMode::Fit),
            placed(326, 0, 1267, 950)
        );
    }

    #[test]
    fn fit_keeps_the_proportions_and_centers_the_frame() {
        assert_eq!(
            letterbox_with_mode((1000, 700), (320, 240), ScaleMode::Fit),
            placed(33, 0, 933, 700)
        );
        assert_eq!(
            letterbox_with_mode((320, 240), (320, 240), ScaleMode::Fit),
            placed(0, 0, 320, 240)
        );
        let tiny = letterbox_with_mode((1, 1), (320, 240), ScaleMode::Fit).expect("a pixel");
        assert!(tiny.width >= 1 && tiny.height >= 1);
    }

    #[test]
    fn fit_draws_nothing_where_there_is_no_area() {
        assert_eq!(
            letterbox_with_mode((0, 100), (320, 240), ScaleMode::Fit),
            None
        );
        assert_eq!(
            letterbox_with_mode((100, 100), (320, 0), ScaleMode::Fit),
            None
        );
    }

    #[test]
    fn integer_mode_is_the_whole_multiple_letterbox() {
        assert_eq!(
            letterbox_with_mode((1000, 700), (320, 240), ScaleMode::Integer),
            letterbox((1000, 700), (320, 240))
        );
    }

    #[test]
    fn the_scale_mode_defaults_to_fit_and_integer_is_asked_for_in_the_query() {
        assert_eq!(ScaleMode::default(), ScaleMode::Fit);
        assert_eq!(ScaleMode::from_query(""), ScaleMode::Fit);
        assert_eq!(ScaleMode::from_query("?scale=integer"), ScaleMode::Integer);
        assert_eq!(
            ScaleMode::from_query("?game=a.zip&scale=INTEGER&x=1"),
            ScaleMode::Integer
        );
        assert_eq!(ScaleMode::from_query("?scale=fit"), ScaleMode::Fit);
        assert_eq!(ScaleMode::from_query("?scale=bogus"), ScaleMode::Fit);
    }

    #[test]
    fn stretch_fills_the_buffer_and_gives_up_the_proportions() {
        assert_eq!(
            letterbox_with_mode((1000, 700), (320, 240), ScaleMode::Stretch),
            placed(0, 0, 1000, 700)
        );
        assert_eq!(
            letterbox_with_mode((1, 1), (320, 240), ScaleMode::Stretch),
            placed(0, 0, 1, 1)
        );
        assert_eq!(
            letterbox_with_mode((0, 700), (320, 240), ScaleMode::Stretch),
            None
        );
    }

    #[test]
    fn the_query_can_ask_for_any_scale_mode_and_otherwise_leaves_it_to_the_settings() {
        assert_eq!(ScaleMode::asked_for(""), None);
        assert_eq!(ScaleMode::asked_for("?scale=bogus"), None);
        assert_eq!(
            ScaleMode::asked_for("?scale=stretch"),
            Some(ScaleMode::Stretch)
        );
        assert_eq!(ScaleMode::asked_for("?x=1&scale=FIT"), Some(ScaleMode::Fit));
        assert_eq!(ScaleMode::from_query("?scale=stretch"), ScaleMode::Stretch);
    }

    #[test]
    fn every_frame_is_presented_only_when_the_address_asks() {
        assert!(!presents_every_frame(""));
        assert!(!presents_every_frame("?present_all=0"));
        assert!(presents_every_frame("?game=x&present_all=1"));
    }

    #[test]
    fn the_settings_modes_become_the_presenters() {
        use wolf_host::{FilterMode as Filter, ScaleMode as Scale};
        assert_eq!(ScaleMode::from(Scale::AspectFit), ScaleMode::Fit);
        assert_eq!(ScaleMode::from(Scale::IntegerScale), ScaleMode::Integer);
        assert_eq!(ScaleMode::from(Scale::Stretch), ScaleMode::Stretch);
        assert_eq!(FilterMode::from(Filter::Nearest), FilterMode::Nearest);
        assert_eq!(FilterMode::from(Filter::Linear), FilterMode::Linear);
        assert_eq!(
            FilterMode::from(Filter::SharpBilinear),
            FilterMode::SharpBilinear
        );
    }

    #[test]
    fn extend_map_asks_for_the_canvas_shape_only_when_on_and_laid_out() {
        assert_eq!(extend_aspect(true, (2000, 1000)), Some(2.0));
        assert_eq!(extend_aspect(false, (2000, 1000)), None);
        assert_eq!(extend_aspect(true, (0, 1000)), None);
        assert_eq!(extend_aspect(true, (2000, 0)), None);
    }

    #[test]
    fn the_filter_modes_map_to_the_sampling_they_name() {
        assert_eq!(FilterMode::default(), FilterMode::Nearest);
        assert_eq!(FilterMode::Nearest.gl_filter(), Gl::NEAREST);
        assert_eq!(FilterMode::Linear.gl_filter(), Gl::LINEAR);
        assert_eq!(FilterMode::SharpBilinear.gl_filter(), Gl::LINEAR);
        assert_eq!(FilterMode::Nearest.image_rendering(), "pixelated");
        assert_eq!(FilterMode::Linear.image_rendering(), "auto");
    }

    #[test]
    fn the_buffer_follows_the_css_size_and_the_pixel_ratio() {
        assert_eq!(buffer_size((412, 915), 2.625), (1082, 2402));
        assert_eq!(buffer_size((800, 600), 1.0), (800, 600));
        // An unlaid-out canvas or a nonsense ratio still gives a pixel.
        assert_eq!(buffer_size((0, -3), 1.0), (1, 1));
        assert_eq!(buffer_size((100, 100), f64::NAN), (100, 100));
        assert_eq!(buffer_size((100, 100), 0.0), (100, 100));
        assert_eq!(buffer_size((100_000, 10), 1.0), (16_384, 10));
    }
}
