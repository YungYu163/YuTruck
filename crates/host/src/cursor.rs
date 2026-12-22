//! 螢幕游標：由主機直接畫進每一幀共享給遊戲的畫面，滑鼠到哪它到哪。
//!
//! 以前由頁面自己畫（`ui/src/cabin/shell/Cursor.tsx`），每次移動要繞一大圈才
//! 顯示：主機傳給頁面、頁面畫下一幀、Windows 合成並擷取、遊戲在下一幀畫出
//! （owner 2026-10-27：游標比手慢三四幀，遊戲 30 fps 時更甚）。在這裡畫，
//! 移動在遊戲取的下一幀就出現。頁面仍收到每次移動與點擊（懸停、按下），並
//! 回報游標底下是否光亮（`Cursor::set_light`）：光底下游標轉暗，與從前一樣。
//!
//! 外觀與頁面版相同（`shell.css` 的 `.cursor`）：柔和的白點加一圈邊、影在
//! 外側、按下時縮小、光底下轉暗、久未觸碰淡出。每種變化按頁面自己的曲線與
//! 時間走。頁面排版較高時被壓進幀裏（`webview::Stage::set_page_place`），
//! 圓點也一同被壓；遊戲把幀拉回原狀，它便回復圓形。

use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
    D2D1_COLOR_SPACE_SRGB, D2D1_COMBINE_MODE_EXCLUDE, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_MULTI_THREADED, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap1, ID2D1DeviceContext,
    ID2D1Factory1, ID2D1Geometry, ID2D1GeometrySink, ID2D1GradientStopCollection, ID2D1PathGeometry,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::core::{Interface, Result};
use windows_numerics::{Matrix3x2, Vector2};

use crate::gpu::Gpu;

// ---------------------------------------------------------------------------
// 外觀與節奏常數
// ---------------------------------------------------------------------------

/// 圓點半徑、其邊內側的圈寬、影的下移與模糊（CSS 的模糊半徑：高斯 sigma 為
/// 其一半），單位是頁面像素（`shell.css` 的 `.cursor-dot`）。
const DOT_RADIUS: f32 = 22.0;
const RING_WIDTH: f32 = 2.0;
const SHADOW_DROP: f32 = 4.0;
const SHADOW_SOFTNESS: f32 = 16.0;
/// 按下時縮到幾小。
const PRESS_SHRINK: f32 = 0.82;
/// 久未觸碰多久後淡出（`Cursor.tsx` 的 `IDLE_MS`）。
const IDLE_LIMIT: Duration = Duration::from_secs(5);
/// 每種變化的時長，與頁面的轉場相同：淡入淡出、縮放、顏色。
const FADE_TIME: Duration = Duration::from_millis(600);
const SHRINK_TIME: Duration = Duration::from_millis(120);
const TONE_TIME: Duration = Duration::from_millis(260);

/// Apple 的曲線，YestPlay 所有轉場都按它走（`shell.css` 的 `--motion-ease`：
/// 臨界阻尼彈簧 `1 - (1 + wt)e^-wt`，在終點安頓），取樣相同，取樣之間直線
/// 連接，如 CSS 的 `linear()`。
const MOTION_SAMPLES: [f32; 25] = [
    0.0, 0.0575, 0.1803, 0.3208, 0.4551, 0.5729, 0.6711, 0.7501, 0.8122, 0.8601, 0.8966, 0.924, 0.9445, 0.9596, 0.9708,
    0.9789, 0.9848, 0.9891, 0.9922, 0.9944, 0.996, 0.9972, 0.998, 0.9986, 1.0,
];

/// 曲線在 `t`（0 至 1）的值：夾入範圍後在相鄰取樣之間線性插值。
fn sample_motion(t: f32) -> f32 {
    let at = t.clamp(0.0, 1.0) * (MOTION_SAMPLES.len() - 1) as f32;
    let below = (at as usize).min(MOTION_SAMPLES.len() - 2);
    let fraction = at - below as f32;
    MOTION_SAMPLES[below] + (MOTION_SAMPLES[below + 1] - MOTION_SAMPLES[below]) * fraction
}

/// 一個值在一段時間內按曲線由一端走到另一端。
#[derive(Clone, Copy, Debug)]
struct Motion {
    start_value: f32,
    end_value: f32,
    began: Instant,
    span: Duration,
}

impl Motion {
    /// 已安頓在 `value` 的變化（不再移動）。
    fn settled(value: f32, now: Instant) -> Self {
        Self { start_value: value, end_value: value, began: now, span: Duration::ZERO }
    }

    fn current(&self, now: Instant) -> f32 {
        if self.span.is_zero() {
            return self.end_value;
        }
        let t = now.saturating_duration_since(self.began).as_secs_f32() / self.span.as_secs_f32();
        self.start_value + (self.end_value - self.start_value) * sample_motion(t)
    }

    /// 在 `span` 內改往 `end_value`，由現在所在的位置出發（中途改主意也由
    /// 當下位置續走）；目標相同就不重啟。
    fn retarget(&mut self, end_value: f32, span: Duration, now: Instant) {
        if end_value != self.end_value {
            *self = Self { start_value: self.current(now), end_value, began: now, span };
        }
    }

    /// 立即跳到 `value` 並安頓。
    fn jump_to(&mut self, value: f32, now: Instant) {
        *self = Self::settled(value, now);
    }
}

/// 按下狀態換成 0 或 1 的混合量。
fn press_amount(pressed: bool) -> f32 {
    f32::from(u8::from(pressed))
}

// ---------------------------------------------------------------------------
// 對外型別
// ---------------------------------------------------------------------------

/// 頁面在幀上的位置：左與上（幀像素），以及它向下被壓的程度（每頁面像素
/// 佔多少幀行）：整幀、排版較高被壓、或巴士 Gps 部分的玻璃
/// （`yestplay_shared::page_place`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub left: f32,
    pub top: f32,
    pub squeeze: f32,
}

impl Placement {
    /// 頁面座標 (`x`, `y`) 對應的幀像素。
    pub fn frame_point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.left + x, self.top + y * self.squeeze)
    }
}

/// 游標現在的模樣，待畫：位置（頁面像素）、可見程度（0 至 1）、大小
/// （1 為靜止時）、暗度（0 為白、1 為暗，光底下用）與按下顏色的程度
/// （0 至 1）；以及它可出現的範圍（`Area`；`None` 為任何地方）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub x: f32,
    pub y: f32,
    pub opacity: f32,
    pub scale: f32,
    pub tone: f32,
    pub press: f32,
    pub area: Option<Area>,
}

/// 游標可出現的範圍，頁面說了算（`cursorArea`）：CarPlay 區域，圓角與其
/// 黑色圓角一致，略在幀邊之內（頁面像素）。Owner 2026-11-03：游標任何
/// 時候都在黑圓角之下；也永不在幀最外一圈像素上，遊戲會把那圈重複到
/// 螢幕邊緣（Smart Dash 的：角落的游標會照亮邊框）。
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub radius: f32,
}

/// 這一圈滑鼠在頁面裏的狀態，由指標那邊交來（`pointer::Pointer::update`）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mouse {
    /// 玩家按著互動鍵：滑鼠在頁面裏。
    pub active: bool,
    pub x: f32,
    pub y: f32,
    pub pressed: bool,
    /// 這一圈移動、點擊或捲動過。
    pub used: bool,
}

// ---------------------------------------------------------------------------
// 游標狀態
// ---------------------------------------------------------------------------

pub struct Cursor {
    engaged: bool,
    pos_x: f32,
    pos_y: f32,
    is_pressed: bool,
    over_light: bool,
    visible_area: Option<Area>,
    last_activity: Instant,
    fade: Motion,
    size: Motion,
    shade: Motion,
    press_mix: Motion,
}

impl Cursor {
    pub fn new(now: Instant) -> Self {
        Self {
            engaged: false,
            pos_x: 0.0,
            pos_y: 0.0,
            is_pressed: false,
            over_light: false,
            visible_area: None,
            last_activity: now,
            fade: Motion::settled(0.0, now),
            size: Motion::settled(1.0, now),
            shade: Motion::settled(0.0, now),
            press_mix: Motion::settled(0.0, now),
        }
    }

    /// 每圈跟隨滑鼠：進入頁面立即顯示，久未觸碰淡出、再用又回來。放開
    /// （鬆開互動鍵）也當未觸碰（owner 2026-10-27：以前立即消失）：留在
    /// 原地、按下狀態鬆開、按未觸碰淡出；未消失就再拿起，由當下狀態續走。
    pub fn follow(&mut self, mouse: Mouse, now: Instant) {
        if !mouse.active {
            self.release(now);
            return;
        }
        self.engage(mouse, now);
        (self.pos_x, self.pos_y) = (mouse.x, mouse.y);
        if mouse.used || mouse.pressed != self.is_pressed {
            self.last_activity = now;
        }
        self.is_pressed = mouse.pressed;
        self.size.retarget(if mouse.pressed { PRESS_SHRINK } else { 1.0 }, SHRINK_TIME, now);
        self.press_mix.retarget(press_amount(mouse.pressed), TONE_TIME, now);
        // 按著鍵時不淡出：拖拽中途停頓，游標不該消失。
        let idle = !mouse.pressed && self.idle_expired(now);
        self.fade.retarget(if idle { 0.0 } else { 1.0 }, FADE_TIME, now);
    }

    /// 放開互動鍵：按下狀態鬆開，只准淡出、永不顯示；未觸碰夠久就開始淡。
    fn release(&mut self, now: Instant) {
        if self.engaged {
            self.engaged = false;
            self.is_pressed = false;
            self.size.retarget(1.0, SHRINK_TIME, now);
            self.press_mix.retarget(0.0, TONE_TIME, now);
        }
        if self.idle_expired(now) {
            self.fade.retarget(0.0, FADE_TIME, now);
        }
    }

    /// 拿起互動鍵的第一圈：活動時刻更新；已完全消失就在滑鼠處立即顯示，
    /// 還看得見就由當下狀態續走。
    fn engage(&mut self, mouse: Mouse, now: Instant) {
        if self.engaged {
            return;
        }
        self.engaged = true;
        self.last_activity = now;
        if self.fade.current(now) <= 0.0 {
            self.fade.jump_to(1.0, now);
            self.size.jump_to(if mouse.pressed { PRESS_SHRINK } else { 1.0 }, now);
            self.press_mix.jump_to(press_amount(mouse.pressed), now);
        }
    }

    fn idle_expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_activity) >= IDLE_LIMIT
    }

    /// 游標底下是否光亮，頁面說了算（光底下轉暗）。
    pub fn set_light(&mut self, light: bool, now: Instant) {
        self.over_light = light;
        self.shade.retarget(f32::from(u8::from(light)), TONE_TIME, now);
    }

    /// 它可出現的範圍，頁面說了算（`None` 為任何地方，頁面未說之前）。
    pub fn set_area(&mut self, area: Option<Area>) {
        self.visible_area = area;
    }

    /// 現在的模樣（`None` 為完全看不見）。
    pub fn look(&self, now: Instant) -> Option<Look> {
        let opacity = self.fade.current(now);
        (opacity > 0.0).then(|| Look {
            x: self.pos_x,
            y: self.pos_y,
            opacity,
            scale: self.size.current(now),
            tone: self.shade.current(now),
            press: self.press_mix.current(now),
            area: self.visible_area,
        })
    }
}

// ---------------------------------------------------------------------------
// 顏色
// ---------------------------------------------------------------------------

/// sRGB 顏色（0 至 1）連其透明度，直通（非預乘）。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgba {
    red: f32,
    green: f32,
    blue: f32,
    alpha: f32,
}

const fn white_with(alpha: f32) -> Rgba {
    Rgba { red: 1.0, green: 1.0, blue: 1.0, alpha }
}

const fn black_with(alpha: f32) -> Rgba {
    Rgba { red: 0.0, green: 0.0, blue: 0.0, alpha }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 兩色之間過渡，如 CSS 在兩色之間走（預乘）。
fn blend_premultiplied(from: Rgba, to: Rgba, t: f32) -> Rgba {
    let alpha = lerp(from.alpha, to.alpha, t);
    if alpha <= 0.0 {
        return black_with(0.0);
    }
    let channel = |x: f32, y: f32| lerp(x * from.alpha, y * to.alpha, t) / alpha;
    Rgba { red: channel(from.red, to.red), green: channel(from.green, to.green), blue: channel(from.blue, to.blue), alpha }
}

/// `look` 的暗度與按下程度下，游標的顏色（`shell.css` 的 `.cursor-dot`、
/// `.pressed`、`.on-light`）：填充、圈邊、影。
fn palette_for(look: &Look) -> (Rgba, Rgba, Rgba) {
    let on_dark = blend_premultiplied(white_with(0.35), white_with(0.6), look.press);
    let on_light = blend_premultiplied(black_with(0.2), black_with(0.36), look.press);
    let fill = blend_premultiplied(on_dark, on_light, look.tone);
    let ring = blend_premultiplied(white_with(0.85), black_with(0.72), look.tone);
    let shadow = blend_premultiplied(black_with(0.35), black_with(0.18), look.tone);
    (fill, ring, shadow)
}

/// 誤差函數的近似（Abramowitz and Stegun 7.1.26，柔影綽綽有餘）。
fn erf_approx(x: f32) -> f32 {
    let sign = x.signum();
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let y = 1.0
        - (((((1.061_405_4 * t - 1.453_152_1) * t) + 1.421_413_8) * t - 0.284_496_74) * t + 0.254_829_6)
            * t
            * (-x * x).exp();
    sign * y
}

/// 影的顏色在圓點邊外 `past_edge` 頁面像素處看見多少（負數為在點之下），
/// 模糊的高斯 `sigma`：直邊經模糊，如 CSS 模糊影子。
fn shadow_strength(past_edge: f32, sigma: f32) -> f32 {
    // 正態分佈的尾部。
    0.5 * (1.0 - erf_approx(past_edge / (sigma * std::f32::consts::SQRT_2)))
}

/// Direct2D 用的顏色，透明度直通（Direct2D 的筆刷與漸層會自行預乘）。
fn to_d2d(colour: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: colour.red, g: colour.green, b: colour.blue, a: colour.alpha }
}

/// `colour` 按 `light` 縮放亮度（見 `brightness.rs`）。
fn apply_light(colour: Rgba, light: f32) -> Rgba {
    if light >= 1.0 {
        return colour;
    }
    let dim = |value: f32| crate::brightness::dimmed(value, light);
    Rgba { red: dim(colour.red), green: dim(colour.green), blue: dim(colour.blue), alpha: colour.alpha }
}

// ---------------------------------------------------------------------------
// Direct2D 繪製
// ---------------------------------------------------------------------------

/// 以 Direct2D 在主機裝置上把游標畫進與遊戲共享的幀。
pub struct Painter {
    d2d_factory: ID2D1Factory1,
    d2d_context: ID2D1DeviceContext,
    /// 共享幀作為 Direct2D 繪圖目標（上下文的目標，與它一同持有）。
    _held_target: ID2D1Bitmap1,
}

impl Painter {
    /// 為 `texture`（共享幀：渲染目標，B8G8R8A8）在 `gpu` 的裝置上建畫具。
    pub fn new(gpu: &Gpu, texture: &ID3D11Texture2D) -> Result<Self> {
        // SAFETY: 在主機活著的裝置與紋理上做普通 Direct2D 呼叫；每份描述都是
        // 本地變數。工廠是多執行緒的：裝置與 Windows 擷取執行緒共享（`gpu`）。
        unsafe {
            let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?;
            let device = d2d_factory.CreateDevice(&gpu.device.cast::<IDXGIDevice>()?)?;
            let d2d_context = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let properties = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let target =
                d2d_context.CreateBitmapFromDxgiSurface(&texture.cast::<IDXGISurface>()?, Some(&properties))?;
            d2d_context.SetTarget(&target);
            Ok(Self { d2d_factory, d2d_context, _held_target: target })
        }
    }

    /// 把 `look` 畫在幀現有內容之上，頁面在幀上的位置由 `placement` 決定，
    /// 顏色亮度按 `light` 縮放，與幀本身一致（見 `brightness.rs`）。
    pub fn draw(&self, look: &Look, placement: Placement, light: f32) -> Result<()> {
        let (fill, ring, shadow) = palette_for(look);
        let (fill, ring) = (apply_light(fill, light), apply_light(ring, light));
        let radius = DOT_RADIUS * look.scale;
        let down = SHADOW_DROP * look.scale;
        let sigma = SHADOW_SOFTNESS / 2.0 * look.scale;
        let centre = Vector2 { X: look.x, Y: look.y };
        let dot = circle(centre, radius);
        // SAFETY: 在活著的上下文與其目標上做普通 Direct2D 呼叫；筆刷、幾何與
        // 圖層參數都是活過整個繪製的本地變數。
        unsafe {
            let context = &self.d2d_context;
            context.BeginDraw();
            // 頁面像素：頁面在幀上的位置，壓進幀裏。
            let Placement { left, top, squeeze } = placement;
            context.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: squeeze, M31: left, M32: top });
            // 整個游標作為一體看見：淡入淡出，且只在其範圍內（黑圓角之下）。
            let area_mask = match look.area {
                Some(area) => Some(self.area_geometry(&area)?),
                None => None,
            };
            let mut whole = make_layer(look.opacity, area_mask);
            context.PushLayer(&whole, None);

            // 影，只在點外（CSS 把外影裁在元素之外）：周圍一塊挖去圓點本身。
            let reach = radius + down + 3.0 * sigma;
            let around = rect_around(look.x, look.y, reach);
            let shadow_mask = self.shadow_clip_geometry(&around, &dot)?;
            let mut clipped = make_layer(1.0, Some(shadow_mask));
            context.PushLayer(&clipped, None);
            let edge = radius + 3.0 * sigma;
            let stops = shadow_stops(shadow.alpha, radius, sigma, edge);
            let stops = context.CreateGradientStopCollection(
                &stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
            )?;
            let gradient = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: Vector2 { X: look.x, Y: look.y + down },
                gradientOriginOffset: Vector2::default(),
                radiusX: edge,
                radiusY: edge,
            };
            let brush =
                context.CreateRadialGradientBrush(&gradient, None, &stops.cast::<ID2D1GradientStopCollection>()?)?;
            let spread = circle(gradient.center, edge);
            context.FillEllipse(&spread, &brush);
            context.PopLayer();
            // 圖層的遮罩由我們釋放（參數持有它但不會丟棄它）。
            drop(std::mem::ManuallyDrop::take(&mut clipped.geometricMask));

            // 圓點，以及其邊內側的圈。
            let brush = context.CreateSolidColorBrush(&to_d2d(fill), None)?;
            context.FillEllipse(&dot, &brush);
            let width = RING_WIDTH * look.scale;
            let rim = circle(centre, radius - width / 2.0);
            let brush = context.CreateSolidColorBrush(&to_d2d(ring), None)?;
            context.DrawEllipse(&rim, &brush, width, None);

            context.PopLayer();
            drop(std::mem::ManuallyDrop::take(&mut whole.geometricMask));
            context.SetTransform(&Matrix3x2::identity());
            context.EndDraw(None, None)
        }
    }

    /// `area` 的形狀：矩形，圓角。
    fn area_geometry(&self, area: &Area) -> Result<ID2D1Geometry> {
        let rect = D2D_RECT_F { left: area.left, top: area.top, right: area.right, bottom: area.bottom };
        let rounded = D2D1_ROUNDED_RECT { rect, radiusX: area.radius.max(0.0), radiusY: area.radius.max(0.0) };
        // SAFETY: 在本地描述上做普通 Direct2D 幾何呼叫。
        unsafe { self.d2d_factory.CreateRoundedRectangleGeometry(&rounded)?.cast() }
    }

    /// `area` 挖去 `dot` 之後的形狀。
    fn shadow_clip_geometry(&self, area: &D2D_RECT_F, dot: &D2D1_ELLIPSE) -> Result<ID2D1Geometry> {
        // SAFETY: 普通 Direct2D 幾何呼叫；幾何使用前接收器已關閉。
        unsafe {
            let area = self.d2d_factory.CreateRectangleGeometry(area)?;
            let dot = self.d2d_factory.CreateEllipseGeometry(dot)?;
            let path: ID2D1PathGeometry = self.d2d_factory.CreatePathGeometry()?.cast()?;
            let sink: ID2D1GeometrySink = path.Open()?;
            area.CombineWithGeometry(&dot, D2D1_COMBINE_MODE_EXCLUDE, None, 0.25, &sink)?;
            sink.Close()?;
            path.cast()
        }
    }
}

/// 以 `centre` 為心、`radius` 為半徑的圓。
fn circle(centre: Vector2, radius: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE { point: centre, radiusX: radius, radiusY: radius }
}

/// 以 (`x`, `y`) 為心、向四邊伸 `reach` 的矩形。
fn rect_around(x: f32, y: f32, reach: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x - reach, top: y - reach, right: x + reach, bottom: y + reach }
}

/// 影的徑向漸層停點：由中心到 `edge` 共十三點，透明度按影在該距離的強度。
fn shadow_stops(shadow_alpha: f32, radius: f32, sigma: f32, edge: f32) -> Vec<D2D1_GRADIENT_STOP> {
    (0..=12)
        .map(|step| {
            let at = edge * step as f32 / 12.0;
            let alpha = shadow_alpha * shadow_strength(at - radius, sigma);
            D2D1_GRADIENT_STOP { position: at / edge, color: to_d2d(black_with(alpha)) }
        })
        .collect()
}

/// 一層圖層，以 `opacity` 的程度看見，如給了 `mask` 就裁在它之內。
fn make_layer(opacity: f32, mask: Option<ID2D1Geometry>) -> D2D1_LAYER_PARAMETERS1 {
    D2D1_LAYER_PARAMETERS1 {
        contentBounds: D2D_RECT_F { left: f32::MIN, top: f32::MIN, right: f32::MAX, bottom: f32::MAX },
        geometricMask: std::mem::ManuallyDrop::new(mask),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mouse(x: f32, y: f32, pressed: bool, used: bool) -> Mouse {
        Mouse { active: true, x, y, pressed, used }
    }

    #[test]
    fn follows_apples_curve() {
        assert_eq!(sample_motion(0.0), 0.0);
        assert_eq!(sample_motion(1.0), 1.0);
        assert!((sample_motion(0.5) - 0.9445).abs() < 1e-4);
        // 兩取樣之間直線，且一路向前。
        assert!((sample_motion(1.0 / 48.0) - 0.0575 / 2.0).abs() < 1e-4);
        assert!((0..100).all(|i| sample_motion(i as f32 / 100.0) <= sample_motion((i + 1) as f32 / 100.0)));
    }

    #[test]
    fn shows_at_once_and_stays_a_while_let_go() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let mut cursor = Cursor::new(start);
        // 從未拿起過（YestPlay 剛啟動）：甚麼時候都沒有。
        cursor.follow(Mouse::default(), start);
        assert_eq!(cursor.look(start), None);
        cursor.follow(mouse(100.0, 50.0, true, true), later(10));
        let look = cursor.look(later(10)).unwrap();
        assert_eq!((look.x, look.y, look.opacity), (100.0, 50.0, 1.0));
        // 放開（當時按著）：留在原地、按下鬆開，直到最後使用後五秒……
        for ms in [20, 2_000, 5_009] {
            cursor.follow(Mouse::default(), later(ms));
        }
        let still = cursor.look(later(5_009)).unwrap();
        assert_eq!((still.x, still.y, still.opacity, still.scale), (100.0, 50.0, 1.0, 1.0));
        // ……然後按未觸碰淡出，消失。
        cursor.follow(Mouse::default(), later(5_010));
        cursor.follow(Mouse::default(), later(5_310));
        let fading = cursor.look(later(5_310)).unwrap().opacity;
        assert!(fading > 0.0 && fading < 0.1, "{fading}");
        cursor.follow(Mouse::default(), later(5_700));
        assert_eq!(cursor.look(later(5_700)), None);
        // 再拿起：在滑鼠處立即顯示。
        cursor.follow(mouse(30.0, 40.0, false, false), later(6_000));
        assert_eq!(cursor.look(later(6_000)).unwrap().opacity, 1.0);
        // 放開後未消失就再拿起：由當下續走，不重新顯示。
        cursor.follow(Mouse::default(), later(6_100));
        cursor.follow(mouse(31.0, 40.0, false, true), later(6_200));
        let back = cursor.look(later(6_200)).unwrap();
        assert_eq!((back.x, back.opacity), (31.0, 1.0));
    }

    #[test]
    fn fades_away_untouched_and_back_as_its_used() {
        let start = Instant::now();
        let mut cursor = Cursor::new(start);
        cursor.follow(mouse(10.0, 10.0, false, true), start);
        let later = |ms| start + Duration::from_millis(ms);
        // 未觸碰：五秒內看得見，然後用 600 毫秒淡出。
        cursor.follow(mouse(10.0, 10.0, false, false), later(4_999));
        assert_eq!(cursor.look(later(4_999)).unwrap().opacity, 1.0);
        cursor.follow(mouse(10.0, 10.0, false, false), later(5_000));
        let fading = cursor.look(later(5_300)).unwrap().opacity;
        assert!(fading > 0.0 && fading < 0.1, "{fading}");
        assert_eq!(cursor.look(later(5_600)), None);
        // 按著不放，永不淡出。
        let mut held = Cursor::new(start);
        held.follow(mouse(10.0, 10.0, true, true), start);
        held.follow(mouse(10.0, 10.0, true, false), later(9_000));
        assert_eq!(held.look(later(9_000)).unwrap().opacity, 1.0);
        // 再移動：回來，由當下淡入。
        cursor.follow(mouse(12.0, 10.0, false, true), later(6_000));
        let back = cursor.look(later(6_300)).unwrap().opacity;
        assert!(back > 0.9 && back < 1.0, "{back}");
    }

    #[test]
    fn shrinks_while_pressed_and_goes_dark_over_light() {
        let start = Instant::now();
        let mut cursor = Cursor::new(start);
        cursor.follow(mouse(10.0, 10.0, false, true), start);
        cursor.follow(mouse(10.0, 10.0, true, false), start);
        cursor.set_light(true, start);
        let later = start + Duration::from_millis(300);
        let look = cursor.look(later).unwrap();
        assert!((look.scale - PRESS_SHRINK).abs() < 1e-3);
        assert!((look.tone - 1.0).abs() < 1e-2 && (look.press - 1.0).abs() < 1e-2);
        let (fill, ring, _) = palette_for(&look);
        assert!(fill.red < 0.01 && (fill.alpha - 0.36).abs() < 0.01, "{fill:?}");
        assert!(ring.red < 0.01 && (ring.alpha - 0.72).abs() < 0.01, "{ring:?}");
    }

    #[test]
    fn a_page_on_a_buss_glass_has_its_points_where_its_glass_is_on_the_frame() {
        // 整幀，排版 1280 x 793（壓成 720 / 793）：直落，壓縮。
        let whole = Placement { left: 0.0, top: 0.0, squeeze: 720.0 / 793.0 };
        assert_eq!(whole.frame_point(100.0, 793.0), (100.0, 720.0));
        // Oyuncuyusbis 的平板玻璃（`yestplay_shared::page_place`）：頁面角落在幀上 (27, 15)，
        // 其 744 行壓在 690 行上。
        let tablet = Placement { left: 27.0, top: 15.0, squeeze: 690.0 / 744.0 };
        assert_eq!(tablet.frame_point(0.0, 0.0), (27.0, 15.0));
        let (x, y) = tablet.frame_point(1226.0, 744.0);
        assert!((x - 1253.0).abs() < 1e-3 && (y - 705.0).abs() < 1e-3, "{x}, {y}");
    }

    #[test]
    fn colours_mix_as_css_mixes_them() {
        // 白與全透黑之間一半：白色，看見一半（預乘，不是灰）。
        let half = blend_premultiplied(white_with(1.0), black_with(0.0), 0.5);
        assert_eq!((half.red, half.alpha), (1.0, 0.5));
        // 頁面靜止時的顏色。
        let rest = Look { x: 0.0, y: 0.0, opacity: 1.0, scale: 1.0, tone: 0.0, press: 0.0, area: None };
        let (fill, ring, shadow) = palette_for(&rest);
        assert_eq!((fill, ring, shadow), (white_with(0.35), white_with(0.85), black_with(0.35)));
    }

    /// 真正的繪製，在這部電腦的 GPU 上：游標在暗半邊與光半邊、靜止、按下轉暗，
    /// 頁面如高頁面般被壓；像素讀回並存成圖片（YESTPLAY_CURSOR_PNG，否則
    /// 暫存資料夾的 yestplay-cursor.png）供查看。
    #[test]
    #[ignore = "draws on the GPU"]
    fn draws_as_the_pages_cursor_looked() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ,
            D3D11_MAPPED_SUBRESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
            D3D11_USAGE_STAGING,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        let (width, height) = (400u32, 160u32);
        let gpu = Gpu::new(None).unwrap();
        // 左半暗（20），右半光（235）。
        let pixels: Vec<u8> = (0..height)
            .flat_map(|_| (0..width).flat_map(|x| if x < width / 2 { [20, 20, 20, 255] } else { [235, 235, 235, 255] }))
            .collect();
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let initial =
            D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: width * 4, SysMemSlicePitch: 0 };
        let (mut texture, mut staging) = (None, None);
        // SAFETY: 在測試自己的裝置上做普通 Direct3D 呼叫；描述與像素是本地變數。
        unsafe { gpu.device.CreateTexture2D(&desc, Some(&initial), Some(&mut texture)).unwrap() };
        let texture = texture.unwrap();
        let painter = Painter::new(&gpu, &texture).unwrap();
        // 頁面高是幀的 1.25 倍：壓成 0.8，圓點畫成 0.8 高。
        let squeeze = 0.8;
        let at = |x: f32, scale: f32, tone: f32, press: f32| Look {
            x,
            y: 80.0 / squeeze,
            opacity: 1.0,
            scale,
            tone,
            press,
            area: None,
        };
        let placement = Placement { left: 0.0, top: 0.0, squeeze };
        painter.draw(&at(100.0, 1.0, 0.0, 0.0), placement, 1.0).unwrap();
        painter.draw(&at(240.0, PRESS_SHRINK, 1.0, 1.0), placement, 1.0).unwrap();
        painter.draw(&at(330.0, 1.0, 1.0, 0.0), placement, 1.0).unwrap();
        // 只在其範圍內：游標在幀左上角，範圍在那裏圓角（半徑 40）、內縮 2。
        let corner = Area { left: 2.0, top: 2.0, right: 398.0, bottom: 158.0 / squeeze, radius: 40.0 };
        painter
            .draw(&Look { x: 8.0, y: 8.0 / squeeze, area: Some(corner), ..at(0.0, 1.0, 0.0, 0.0) }, placement, 1.0)
            .unwrap();

        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut read = vec![0u8; (width * height * 4) as usize];
        // SAFETY: 暫存副本是測試自己的，映射讀取後解除映射；逐行在映射步距內複製。
        unsafe {
            gpu.device.CreateTexture2D(&desc, None, Some(&mut staging)).unwrap();
            let staging = staging.unwrap();
            gpu.context.CopyResource(&staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            for row in 0..height as usize {
                let from = (mapped.pData as *const u8).add(row * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(from, read[row * width as usize * 4..].as_mut_ptr(), width as usize * 4);
            }
            gpu.context.Unmap(&staging, 0);
        }
        let grey = |x: u32, y: u32| read[((y * width + x) * 4) as usize];
        let path = std::env::var_os("YESTPLAY_CURSOR_PNG")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("yestplay-cursor.png"));
        let rgba: Vec<u8> = read.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        image::save_buffer(&path, &rgba, width, height, image::ColorType::Rgba8).unwrap();
        println!("saved {}", path.display());

        // 遠離它：未觸碰。
        assert_eq!(grey(390, 10), 235);
        // 角落的游標：範圍外甚麼都沒有（幀邊、圓角外），圓點畫在範圍內。
        assert_eq!((grey(0, 0), grey(1, 8), grey(8, 1), grey(4, 4)), (20, 20, 20, 20));
        assert!(grey(24, 14) > 40, "the dot within its area: {}", grey(24, 14));
        // 靜止時中心，白色 0.35 蓋在 20 上：約 101。
        let middle = grey(100, 80);
        assert!((95..=108).contains(&middle), "rest middle {middle}");
        // 其圈邊，白色 0.85，邊內一像素（22 頁面像素：橫向未壓）。
        let ring = grey(100 + 21, 80);
        assert!(ring > 180, "ring {ring}");
        // 光底下轉暗：黑色 0.2 蓋在 235 上，約 188。
        let dark = grey(330, 80);
        assert!((180..=196).contains(&dark), "dark middle {dark}");
        // 其下的影比其上暗，圓點中心之下沒有影。
        let (below, above) = (grey(330, 80 + 22 + 3), grey(330, 80 - 22 - 3));
        assert!(below < above && above <= 235, "shadow below {below}, above {above}");
        // 被壓：高是寬的 0.8（22 幀像素的 17.6）：下 16 在內，下 19 在外。
        assert!(grey(100, 80 + 16) > 60, "inside the squeezed dot");
        assert!(grey(100, 80 + 19) < 40, "past the squeezed dot");
    }

    #[test]
    fn its_shadow_softens_past_its_edge() {
        assert!((shadow_strength(0.0, 8.0) - 0.5).abs() < 1e-3);
        assert!(shadow_strength(-24.0, 8.0) > 0.99);
        assert!(shadow_strength(24.0, 8.0) < 0.01);
        assert!(shadow_strength(4.0, 8.0) < shadow_strength(2.0, 8.0));
    }

    #[test]
    fn the_curve_clamps_outside_its_range() {
        assert_eq!(sample_motion(-1.0), 0.0);
        assert_eq!(sample_motion(-0.001), 0.0);
        assert_eq!(sample_motion(1.001), 1.0);
        assert_eq!(sample_motion(100.0), 1.0);
        assert!(sample_motion(f32::NAN).is_nan());
        assert_eq!(sample_motion(f32::INFINITY), 1.0);
        assert_eq!(sample_motion(f32::NEG_INFINITY), 0.0);
    }

    #[test]
    fn a_motion_retargets_from_where_it_is_and_jumps_when_told() {
        let start = Instant::now();
        let mut motion = Motion::settled(0.0, start);
        assert_eq!(motion.current(start + Duration::from_secs(60)), 0.0);
        motion.retarget(1.0, SHRINK_TIME, start);
        let midway = start + SHRINK_TIME / 2;
        let value = motion.current(midway);
        assert!(value > 0.0 && value < 1.0);
        // 中途改主意：由當下值續走，該刻的值不跳。
        motion.retarget(0.0, SHRINK_TIME, midway);
        assert_eq!(motion.current(midway), value);
        assert_eq!(motion.current(midway + SHRINK_TIME), 0.0);
        // 目標相同不重啟：到原定終點已安頓。
        let mut same = Motion::settled(0.0, start);
        same.retarget(1.0, FADE_TIME, start);
        same.retarget(1.0, FADE_TIME, start + Duration::from_millis(300));
        assert_eq!(same.current(start + FADE_TIME), 1.0);
        // 跳躍立即安頓，之後不動。
        same.jump_to(0.25, start);
        assert_eq!(same.current(start), 0.25);
        assert_eq!(same.current(start + Duration::from_secs(60)), 0.25);
    }

    #[test]
    fn blending_hits_its_endpoints_and_clear_stays_clear() {
        assert_eq!(blend_premultiplied(white_with(1.0), black_with(0.0), 0.0), white_with(1.0));
        assert_eq!(blend_premultiplied(white_with(1.0), black_with(0.0), 1.0), black_with(0.0));
        assert_eq!(blend_premultiplied(white_with(0.0), black_with(0.0), 0.5), black_with(0.0));
        assert_eq!(blend_premultiplied(white_with(0.5), white_with(0.5), 0.5), white_with(0.5));
        assert_eq!(press_amount(true), 1.0);
        assert_eq!(press_amount(false), 0.0);
    }

    #[test]
    fn the_palette_at_its_four_corners() {
        let look = |tone: f32, press: f32| Look {
            x: 0.0,
            y: 0.0,
            opacity: 1.0,
            scale: 1.0,
            tone,
            press,
            area: None,
        };
        assert_eq!(palette_for(&look(0.0, 1.0)).0, white_with(0.6));
        let (fill, ring, shadow) = palette_for(&look(1.0, 0.0));
        assert_eq!((fill, ring, shadow), (black_with(0.2), black_with(0.72), black_with(0.18)));
        assert_eq!(palette_for(&look(1.0, 1.0)).0, black_with(0.36));
    }

    #[test]
    fn the_shadow_tail_and_erf_behave_at_the_extremes() {
        assert!(shadow_strength(-100.0, 8.0) > 0.999);
        assert!(shadow_strength(100.0, 8.0) < 0.001);
        // sigma 越大影越柔：邊外同一點看見更多。
        assert!(shadow_strength(8.0, 16.0) > shadow_strength(8.0, 4.0));
        assert!(erf_approx(0.0).abs() < 1e-6);
        assert!(erf_approx(3.0) > 0.999);
        assert!(erf_approx(-3.0) < -0.999);
        assert!((erf_approx(1.0) + erf_approx(-1.0)).abs() < 1e-6);
    }

    #[test]
    fn placement_with_no_squeeze_or_negative_offsets() {
        let flat = Placement { left: -5.0, top: 10.0, squeeze: 0.0 };
        assert_eq!(flat.frame_point(5.0, 100.0), (0.0, 10.0));
        let doubled = Placement { left: 0.0, top: 0.0, squeeze: 2.0 };
        assert_eq!(doubled.frame_point(3.0, 4.0), (3.0, 8.0));
    }

    #[test]
    fn area_and_light_are_reflected_in_the_look() {
        let start = Instant::now();
        let mut cursor = Cursor::new(start);
        assert_eq!(cursor.look(start), None);
        cursor.follow(mouse(10.0, 10.0, false, true), start);
        let area = Area { left: 2.0, top: 2.0, right: 100.0, bottom: 80.0, radius: 12.0 };
        cursor.set_area(Some(area));
        assert_eq!(cursor.look(start).unwrap().area, Some(area));
        cursor.set_area(None);
        assert_eq!(cursor.look(start).unwrap().area, None);
        cursor.set_light(true, start);
        assert_eq!(cursor.look(start + TONE_TIME).unwrap().tone, 1.0);
        cursor.set_light(false, start + TONE_TIME);
        assert_eq!(cursor.look(start + TONE_TIME * 2).unwrap().tone, 0.0);
    }

    #[test]
    fn a_press_change_counts_as_activity() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let mut cursor = Cursor::new(start);
        cursor.follow(mouse(10.0, 10.0, true, true), start);
        // 4.9 秒時鬆開（按下狀態改變，未標記 used）：活動時刻更新。
        cursor.follow(mouse(10.0, 10.0, false, false), later(4_900));
        // 再 4.9 秒未觸碰：距上次活動未滿五秒，仍全見。
        cursor.follow(mouse(10.0, 10.0, false, false), later(9_800));
        assert_eq!(cursor.look(later(9_800)).unwrap().opacity, 1.0);
        // 滿五秒才開始淡。
        cursor.follow(mouse(10.0, 10.0, false, false), later(9_900));
        assert!(cursor.look(later(9_900)).unwrap().opacity > 0.99);
    }

    #[test]
    fn geometry_helpers_place_circles_rects_and_stops() {
        let dot = circle(Vector2 { X: 10.0, Y: 20.0 }, 5.0);
        assert_eq!((dot.point.X, dot.point.Y, dot.radiusX, dot.radiusY), (10.0, 20.0, 5.0, 5.0));
        let rect = rect_around(10.0, 20.0, 3.0);
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), (7.0, 17.0, 13.0, 23.0));
        let stops = shadow_stops(0.35, DOT_RADIUS, SHADOW_SOFTNESS / 2.0, DOT_RADIUS + 3.0 * (SHADOW_SOFTNESS / 2.0));
        assert_eq!(stops.len(), 13);
        assert_eq!(stops[0].position, 0.0);
        assert_eq!(stops[12].position, 1.0);
        assert!(stops[0].color.a > stops[12].color.a);
        assert!(stops.windows(2).all(|pair| pair[0].position < pair[1].position));
        let converted = to_d2d(Rgba { red: 0.1, green: 0.2, blue: 0.3, alpha: 0.4 });
        assert_eq!((converted.r, converted.g, converted.b, converted.a), (0.1, 0.2, 0.3, 0.4));
        assert_eq!(apply_light(white_with(0.5), 1.0), white_with(0.5));
        assert_eq!(apply_light(white_with(0.5), 2.0), white_with(0.5));
    }
}
