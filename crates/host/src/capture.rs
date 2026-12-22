//! 把離屏 WebView2 的畫面以 Windows Graphics Capture 擷取下來，按玩家選定的幀率
//! （預設兼最高 60，另一檔 30）發佈到與遊戲共享的紋理。WGC 只在內容有變時才交幀，
//! 介面靜止時不花任何成本；提早到的幀不會被丟棄，而是留待到期才送出——丟了它，
//! 可能就丟了動畫或游標移動的最後一幀，之後再沒有新幀補上。
//!
//! 螢幕游標在這裡畫：每一幀送出前把游標疊上去（見 `cursor.rs`）。頁面幀以擷取時的
//! 原樣保留，游標移動時直接拿保留的那幀重送、游標畫在新位置，不必等頁面或
//! Windows 重新產生畫面。
//!
//! 執行緒分工：WGC 在自己的執行緒交幀，那邊只把最新一幀放進 `PendingFrame`
//! （一次交換，不碰 GPU）；主機迴圈在到期時發佈（`Capture::flush`），複製只在
//! 那裡發生。信箱的鎖絕不跨 GPU 工作持有：WGC 交幀時可能正持有裝置鎖，而複製
//! 也要拿裝置鎖，鎖跨著複製就會互相等死。

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use westplay_shared::BridgeMapping;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::UI::Composition::Visual;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::core::{IInspectable, Interface, Result};

use crate::brightness::{self, Dimmer};
use crate::cursor::{Look, Painter, Placement};
use crate::gpu::{Gpu, Lock, SharedFrame};

// ---------------------------------------------------------------------------
// 節奏常數與換算
// ---------------------------------------------------------------------------

/// 發佈給遊戲的預設兼最高幀率。Chromium 按顯示器刷新率渲染，玩家可改選 30
/// （`settings::FrameRate`）。
pub const MAX_FPS: u32 = 60;
/// 最高幀率下相鄰兩幀的間隔。
const DEFAULT_PERIOD: Duration = Duration::from_micros(1_000_000 / MAX_FPS as u64);
/// 擷取時序抖動的容忍量：差這麼一點到期也算到期。
const DUE_TOLERANCE: Duration = Duration::from_micros(1_500);
/// 擷取池的幀數：一幀留在信箱、一幀正在發佈、一幀給 WGC 畫入。
const POOL_DEPTH: i32 = 3;
/// 游標在頁面幀之間移動或變化時，最快隔多久可再送一幀（跟得上高速遊戲的取幀，
/// 淡入淡出也順滑）。
const CURSOR_REPAINT_GAP: Duration = Duration::from_millis(6);

/// 某幀率對應的幀間隔；幀率先夾在 1 與最高幀率之間。
fn period_for_rate(fps: u32) -> Duration {
    Duration::from_micros(1_000_000 / u64::from(fps.clamp(1, MAX_FPS)))
}

/// 設定只接受兩個幀率：30 照用，其餘一律當預設最高幀率。
fn accepted_rate(fps: u32) -> u32 {
    if fps == 30 { 30 } else { MAX_FPS }
}

/// 螢幕亮度（0 至 1）夾到合法範圍；非有限值當全亮。
fn sanitized_light(light: f32) -> f32 {
    if light.is_finite() { light.clamp(brightness::LEAST_LIGHT, 1.0) } else { 1.0 }
}

/// 游標重送的最小間隔：預設幀率用較細的游標間隔；選了 30 時跟隨所選幀率，
/// 令該設定真的把這份發佈工作減半，而不只是頁面幀。
fn repaint_gap(rate: u32) -> Duration {
    if rate < MAX_FPS { period_for_rate(rate) } else { CURSOR_REPAINT_GAP }
}

// ---------------------------------------------------------------------------
// 待發佈幀信箱
// ---------------------------------------------------------------------------

/// 尚未發佈的最新擷取幀，以及下一幀何時可送：按所選幀率的排程走（若改用
/// 「距上一幀多久」比較，75 Hz 的串流在預設下會被腰斬成 37.5 fps）。它的鎖
/// 只在換入換出幀的一刻持有，絕不跨 GPU 工作（見模組說明）。
struct PendingFrame<F> {
    state: Mutex<PendingState<F>>,
}

struct PendingState<F> {
    held: Option<F>,
    due_at: Instant,
    period: Duration,
}

impl<F> PendingFrame<F> {
    fn new(now: Instant) -> Self {
        Self { state: Mutex::new(PendingState { held: None, due_at: now, period: DEFAULT_PERIOD }) }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, PendingState<F>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 由現在起改用新排程。縮短間隔時，等待中的幀最遲在一個新間隔後到期；
    /// 拉長間隔時保留現有到期時刻，容許最後一幀早一點送出，慢排程隨後接手。
    fn retime(&self, period: Duration, now: Instant) {
        let mut state = self.lock_state();
        if period < state.period && state.due_at > now + period {
            state.due_at = now + period;
        }
        state.period = period;
    }

    /// 放入新幀，傳回被它取代的那幀（待離開信箱後才釋放）。
    fn offer(&self, frame: F) -> Option<F> {
        self.lock_state().held.replace(frame)
    }

    /// 取出等待中的幀，前提是它的時刻已到（含抖動容忍）。
    fn take_if_due(&self, now: Instant) -> Option<F> {
        let mut state = self.lock_state();
        if now + DUE_TOLERANCE < state.due_at {
            return None;
        }
        state.held.take()
    }

    /// 取出的幀已送出：下一幀在一個間隔後到期，維持排程格線；若已閒置
    /// （過期一整個間隔或更多），則由這一幀起重新起算，不讓幀追趕補送。
    fn mark_sent(&self, now: Instant) {
        let mut state = self.lock_state();
        state.due_at =
            if now >= state.due_at + state.period { now + state.period } else { state.due_at + state.period };
    }

    /// 取出的幀送不出去：放回等待；若期間已有更新的幀進來，則傳回它
    /// （待離開信箱後才釋放）。
    fn restore(&self, frame: F) -> Option<F> {
        let mut state = self.lock_state();
        if state.held.is_some() {
            return Some(frame);
        }
        state.held = Some(frame);
        None
    }
}

/// 信箱裏的幀到期就以 `publish` 發佈（它回報是否送出）：未到期傳回 `None`，
/// 否則傳回是否送出。`publish` 執行前信箱已放開。
fn publish_due<F>(pending: &PendingFrame<F>, now: Instant, publish: impl FnOnce(&F) -> bool) -> Option<bool> {
    let frame = pending.take_if_due(now)?;
    let sent = publish(&frame);
    if sent {
        pending.mark_sent(now);
        drop(frame);
    } else {
        drop(pending.restore(frame));
    }
    Some(sent)
}

// ---------------------------------------------------------------------------
// 擷取管線
// ---------------------------------------------------------------------------

pub struct Capture {
    frame_pool: Direct3D11CaptureFramePool,
    capture_session: GraphicsCaptureSession,
    pending: Arc<PendingFrame<Direct3D11CaptureFrame>>,
    d3d_context: ID3D11DeviceContext,
    shared_frame: Arc<SharedFrame>,
    bridge_map: Arc<BridgeMapping>,
    pub frames: Arc<AtomicU64>,
    /// WGC 交來的幀數（每幀都是頁面重畫一次；有些未到期已被取代）。
    pub arrived: Arc<AtomicU64>,
    /// 因遊戲正複製上一幀而送不出去的次數（之後會再試）。
    pub dropped: Arc<AtomicU64>,
    /// 共享紋理的鎖是否已被遺棄（遊戲持鎖時死去）：管線須重建。
    lock_lost: AtomicBool,
    /// 頁面最後一幀的原樣（未畫游標）：游標移動時在它上面重畫。
    clean_copy: ID3D11Texture2D,
    clean_ready: Cell<bool>,
    /// 畫游標的工具（`None`：這裡拿不到 Direct2D，改由頁面自己畫）。
    cursor_painter: Option<Painter>,
    /// 上次畫進共享幀的游標模樣與時刻；畫游標失敗過沒有（只說一次）。
    last_cursor: Cell<Option<Look>>,
    last_sent_at: Cell<Instant>,
    cursor_error_told: Cell<bool>,
    /// 游標底下在頁面最後一幀裏是光是暗（光底下游標轉暗）。
    backdrop: Option<BackdropProbe>,
    /// 把頁面幀按亮度縮放後複製出去的工具（`None`：拿不到 Direct2D，幀以全亮送出）。
    light_scaler: Option<Dimmer>,
    /// 螢幕亮度（全亮的 0 至 1，見 `brightness.rs`），以及送出的幀上次用的亮度。
    screen_light: Cell<f32>,
    sent_light: Cell<f32>,
    dim_error_told: Cell<bool>,
    /// 所選發佈幀率：30 或最高幀率。
    publish_rate: Cell<u32>,
}

impl Capture {
    pub fn start(gpu: &Gpu, visual: &Visual, shared: Arc<SharedFrame>, bridge: Arc<BridgeMapping>) -> Result<Self> {
        let item = GraphicsCaptureItem::CreateFromVisual(visual)?;
        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &gpu.winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_DEPTH,
            item.Size()?,
        )?;
        let capture_session = frame_pool.CreateCaptureSession(&item)?;
        let _ = capture_session.SetIsCursorCaptureEnabled(false);

        let pending = Arc::new(PendingFrame::new(Instant::now()));
        let arrived = Arc::new(AtomicU64::new(0));
        frame_pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new({
            let pending = pending.clone();
            let arrived_count = arrived.clone();
            move |pool, _| {
                let Some(pool) = pool.as_ref() else { return Ok(()) };
                let frame = pool.TryGetNextFrame()?;
                arrived_count.fetch_add(1, Ordering::Relaxed);
                // 被取代的幀在信箱放開之後才歸還池中。
                drop(pending.offer(frame));
                Ok(())
            }
        }))?;
        capture_session.StartCapture()?;
        let clean_copy = make_clean_copy(gpu, &shared)?;
        let light_scaler = build_light_scaler(gpu, &clean_copy, &shared.texture);
        let cursor_painter = build_cursor_painter(gpu, &shared.texture);
        Ok(Self {
            frame_pool,
            capture_session,
            pending,
            d3d_context: gpu.context.clone(),
            shared_frame: shared,
            bridge_map: bridge,
            frames: Arc::new(AtomicU64::new(0)),
            arrived,
            dropped: Arc::new(AtomicU64::new(0)),
            lock_lost: AtomicBool::new(false),
            clean_copy,
            clean_ready: Cell::new(false),
            cursor_painter,
            last_cursor: Cell::new(None),
            last_sent_at: Cell::new(Instant::now()),
            cursor_error_told: Cell::new(false),
            backdrop: BackdropProbe::new(&gpu.device).ok(),
            light_scaler,
            screen_light: Cell::new(1.0),
            sent_light: Cell::new(1.0),
            dim_error_told: Cell::new(false),
            publish_rate: Cell::new(MAX_FPS),
        })
    }

    /// 由現在起的螢幕亮度（全亮的 0 至 1，見 `brightness::light`）；最後一幀會以它重送。
    pub fn set_light(&self, light: f32) {
        self.screen_light.set(sanitized_light(light));
    }

    /// 由現在起的發佈幀率。只接受設定裏的兩個幀率，其餘當預設。等待中的幀
    /// 保留並按新排程送出，絕不因改幀率被丟棄。
    pub fn set_frame_rate(&self, fps: u32) {
        let fps = accepted_rate(fps);
        if self.publish_rate.replace(fps) != fps {
            self.pending.retime(period_for_rate(fps), Instant::now());
        }
    }

    /// 游標底下是否光亮，以幀面所見為準（不論是誰畫的：駕駛室、網頁、影片、
    /// 駕駛室讓開處的遊戲畫面）；未讀到之前是 `None`。
    pub fn light_under(&self) -> Option<bool> {
        self.backdrop.as_ref().and_then(BackdropProbe::is_light)
    }

    /// 游標是否在這裡畫（否則由頁面自己畫）。
    pub fn draws_cursor(&self) -> bool {
        self.cursor_painter.is_some()
    }

    /// 共享紋理是否已不能再用（其鎖被遺棄）：管線須重建。
    pub fn broken(&self) -> bool {
        self.lock_lost.load(Ordering::Relaxed)
    }

    /// 最新幀在等待且到期就發佈，`cursor` 畫在它現在的位置（頁面在幀上的
    /// 位置由 `placement` 決定）；否則若游標移動或變化、或亮度改了，把頁面
    /// 最後一幀連同新游標重送（主機迴圈每圈呼叫）。
    pub fn flush(&self, cursor: Option<Look>, placement: Placement) {
        if self.broken() {
            return;
        }
        let cursor = cursor.filter(|_| self.cursor_painter.is_some());
        let now = Instant::now();
        let outcome = publish_due(&self.pending, now, |frame| {
            // 拿不到紋理的幀同樣算處理完。
            let Ok(texture) = frame_texture(frame) else { return true };
            match self.stage_and_send(&texture, cursor, placement) {
                Lock::Held => true,
                Lock::Busy => false,
                // 處理完：管線會重建，之後的幀自有新管線接。
                Lock::Abandoned => {
                    self.lock_lost.store(true, Ordering::Relaxed);
                    true
                }
            }
        });
        match outcome {
            Some(true) => self.record_sent(cursor, now),
            Some(false) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            None => {}
        }
        self.probe_backdrop(cursor, placement, now);
        self.repaint_if_needed(outcome, cursor, placement, now);
    }

    /// 游標底下的光暗，不時從頁面最後一幀重讀一次。
    fn probe_backdrop(&self, cursor: Option<Look>, placement: Placement, now: Instant) {
        if let (Some(look), Some(probe)) = (cursor, &self.backdrop)
            && self.clean_ready.get()
        {
            let (x, y) = placement.frame_point(look.x, look.y);
            probe.advance(&self.d3d_context, &self.clean_copy, x, y, now);
        }
    }

    /// 游標移動或變化了、或螢幕亮度改了，而沒有新頁面幀可搭載：把最後一幀
    /// 連同它重送，節奏按 `repaint_gap`。
    fn repaint_if_needed(&self, outcome: Option<bool>, cursor: Option<Look>, placement: Placement, now: Instant) {
        let changed = cursor != self.last_cursor.get() || self.screen_light.get() != self.sent_light.get();
        let waited_long_enough =
            now.saturating_duration_since(self.last_sent_at.get()) >= repaint_gap(self.publish_rate.get());
        if outcome != Some(true) && self.clean_ready.get() && changed && waited_long_enough {
            match self.render_into_shared(cursor, placement) {
                Lock::Held => self.record_sent(cursor, now),
                // 下一圈再試。
                Lock::Busy => {}
                Lock::Abandoned => self.lock_lost.store(true, Ordering::Relaxed),
            }
        }
    }

    /// 一幀已送出，上面畫了 `cursor`：序號與計數推進，記下這次的游標與亮度。
    fn record_sent(&self, cursor: Option<Look>, now: Instant) {
        self.bridge_map.bridge().host.frame_seq.fetch_add(1, Ordering::Release);
        self.frames.fetch_add(1, Ordering::Relaxed);
        self.last_cursor.set(cursor);
        self.sent_light.set(self.screen_light.get());
        self.last_sent_at.set(now);
    }

    /// 保留一幀頁面原樣，再連同游標送出。
    fn stage_and_send(&self, frame: &ID3D11Texture2D, cursor: Option<Look>, placement: Placement) -> Lock {
        // SAFETY: 幀與乾淨副本都活著，副本是共享幀的大小；複製範圍在兩者之內。
        unsafe {
            let mut desc = Default::default();
            frame.GetDesc(&mut desc);
            let region = overlap_box(desc.Width, desc.Height, self.shared_frame.width, self.shared_frame.height);
            self.d3d_context.CopySubresourceRegion(&self.clean_copy, 0, 0, 0, 0, frame, 0, Some(&region));
        }
        self.clean_ready.set(true);
        self.render_into_shared(cursor, placement)
    }

    /// 把頁面最後一幀寫進共享紋理、游標疊在上面，前提是拿得到它的鎖
    /// （拿到並完成即 `Lock::Held`）。
    fn render_into_shared(&self, cursor: Option<Look>, placement: Placement) -> Lock {
        let lock = self.shared_frame.try_lock();
        if lock != Lock::Held {
            return lock;
        }
        // 未全亮時按亮度縮放複製；全亮（或縮放失敗）時原樣複製。
        let light = self.screen_light.get();
        let dimmed = self.try_dim(light);
        if !dimmed {
            // SAFETY: 兩張紋理都活著、大小格式相同；共享那張已上鎖（見上）。
            unsafe { self.d3d_context.CopyResource(&self.shared_frame.texture, &self.clean_copy) };
        }
        let effective_light = if dimmed { light } else { 1.0 };
        self.paint_cursor(cursor, placement, effective_light);
        self.shared_frame.unlock();
        Lock::Held
    }

    /// 試以 `light` 的亮度把乾淨副本縮放寫出；成功傳回真。失敗只記錄一次，
    /// 呼叫方改為原樣複製。
    fn try_dim(&self, light: f32) -> bool {
        if light >= 1.0 {
            return false;
        }
        let Some(scaler) = &self.light_scaler else { return false };
        match scaler.draw(light) {
            Ok(()) => true,
            Err(e) => {
                if !self.dim_error_told.replace(true) {
                    crate::log!("brightness: couldn't be applied: {e}");
                }
                false
            }
        }
    }

    /// 把游標畫到共享幀上（沒有游標或沒有畫具就不畫）；失敗只記錄一次。
    fn paint_cursor(&self, cursor: Option<Look>, placement: Placement, light: f32) {
        if let (Some(look), Some(painter)) = (cursor, &self.cursor_painter)
            && let Err(e) = painter.draw(&look, placement, light)
            && !self.cursor_error_told.replace(true)
        {
            crate::log!("cursor: couldn't be drawn: {e}");
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.capture_session.Close();
        let _ = self.frame_pool.Close();
    }
}

/// 擷取幀的 Direct3D 紋理。
fn frame_texture(frame: &Direct3D11CaptureFrame) -> Result<ID3D11Texture2D> {
    frame
        .Surface()
        // SAFETY: 幀的表面是 Direct3D 表面（擷取自己的幀），呼叫期間活著。
        .and_then(|surface| unsafe { surface.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface() })
}

/// 來源幀與共享幀重疊範圍的複製盒（由左上角起，取兩邊較小者）。
fn overlap_box(frame_width: u32, frame_height: u32, shared_width: u32, shared_height: u32) -> D3D11_BOX {
    D3D11_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: frame_width.min(shared_width),
        bottom: frame_height.min(shared_height),
        back: 1,
    }
}

/// 建立亮度縮放工具；拿不到 Direct2D 就記錄一聲、傳回 `None`（螢幕保持全亮）。
fn build_light_scaler(gpu: &Gpu, clean_copy: &ID3D11Texture2D, shared_texture: &ID3D11Texture2D) -> Option<Dimmer> {
    match Dimmer::new(gpu, clean_copy, shared_texture) {
        Ok(scaler) => Some(scaler),
        Err(e) => {
            crate::log!("brightness: the screen stays at full light, Direct2D couldn't be had here: {e}");
            None
        }
    }
}

/// 建立游標畫具；拿不到 Direct2D 就記錄一聲、傳回 `None`（改由頁面畫游標）。
fn build_cursor_painter(gpu: &Gpu, shared_texture: &ID3D11Texture2D) -> Option<Painter> {
    match Painter::new(gpu, shared_texture) {
        Ok(painter) => Some(painter),
        Err(e) => {
            crate::log!("cursor: drawn by the page, Direct2D couldn't be had here: {e}");
            None
        }
    }
}

// ---------------------------------------------------------------------------
// 游標底下的光暗探測
// ---------------------------------------------------------------------------

/// 從幀裏讀取的游標底下小塊的邊長（像素）。
const PATCH_SIDE: u32 = 24;
/// 小塊多久重讀一次。
const PATCH_EVERY: Duration = Duration::from_millis(50);
/// 游標底下的光亮程度（0 至 1）高過多少就轉暗、低過多少才轉回光：兩者分開，
/// 免得在中間地帶閃爍。
const DARKEN_ABOVE: f32 = 0.6;
const BRIGHTEN_BELOW: f32 = 0.45;

/// 游標底下是光是暗，取自頁面幀原樣（owner 2026-11-09: "it shouldn't care
/// what lies under it, app or not. if light cursor is not visible on whatever is in background, it will go dark.
/// vice versa"）：把游標周圍一小塊複製到可讀紋理，一圈或更久之後不等 GPU
/// 就讀（幀永遠不必等它），然後按游標當時位置再複製一塊。
struct BackdropProbe {
    readback: ID3D11Texture2D,
    /// 等待讀取的那次複製的大小。
    pending_patch: Cell<Option<(u32, u32)>>,
    last_step_at: Cell<Option<Instant>>,
    is_light: Cell<Option<bool>>,
}

impl BackdropProbe {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let desc = bgra_desc(PATCH_SIDE, PATCH_SIDE, true, 0, D3D11_CPU_ACCESS_READ.0 as u32);
        Ok(Self {
            readback: create_bgra_texture(device, &desc)?,
            pending_patch: Cell::new(None),
            last_step_at: Cell::new(None),
            is_light: Cell::new(None),
        })
    }

    fn is_light(&self) -> Option<bool> {
        self.is_light.get()
    }

    /// 先讀之前複製好的小塊（若 GPU 已處理完）；讀完沒有待讀的，就把
    /// `(x, y)`（幀像素）周圍的一塊從 `frame` 複製過來。最多每
    /// `PATCH_EVERY` 做一次。
    fn advance(&self, context: &ID3D11DeviceContext, frame: &ID3D11Texture2D, x: f32, y: f32, now: Instant) {
        if self.last_step_at.get().is_some_and(|at| now.saturating_duration_since(at) < PATCH_EVERY) {
            return;
        }
        self.last_step_at.set(Some(now));
        if let Some((width, height)) = self.pending_patch.get()
            && !self.read_pending(context, width, height)
        {
            // GPU 還未處理完：下一圈再讀，今圈不排新複製。
            return;
        }
        self.queue_patch(context, frame, x, y);
    }

    /// 讀取等待中的小塊並更新光暗判斷；GPU 未處理完傳回假（待讀狀態保留）。
    fn read_pending(&self, context: &ID3D11DeviceContext, width: u32, height: u32) -> bool {
        // SAFETY: 可讀紋理是我們的，映射讀取後解除映射；逐行在映射步距與
        // 複製入的大小之內讀取。
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            let read = context.Map(
                &self.readback,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapped),
            );
            if read.is_err() {
                return false;
            }
            let mut total = 0.0f32;
            for row in 0..height as usize {
                let line = std::slice::from_raw_parts(
                    (mapped.pData as *const u8).add(row * mapped.RowPitch as usize),
                    width as usize * 4,
                );
                total += line.chunks(4).map(pixel_lightness).sum::<f32>();
            }
            context.Unmap(&self.readback, 0);
            let mean = total / (width * height).max(1) as f32;
            let was_light = self.is_light.get() == Some(true);
            self.is_light.set(Some(resolve_light(was_light, mean)));
        }
        true
    }

    /// 把游標現在周圍的小塊（夾在幀內）交給 GPU 立即複製。
    fn queue_patch(&self, context: &ID3D11DeviceContext, frame: &ID3D11Texture2D, x: f32, y: f32) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: 幀活著；描述是本地變數。
        unsafe { frame.GetDesc(&mut desc) };
        let left = patch_origin(x, desc.Width);
        let top = patch_origin(y, desc.Height);
        let (width, height) = (PATCH_SIDE.min(desc.Width), PATCH_SIDE.min(desc.Height));
        let region = D3D11_BOX { left, top, front: 0, right: left + width, bottom: top + height, back: 1 };
        // SAFETY: 兩張紋理都活著；範圍在幀之內、放得進可讀紋理，而它未被映射。
        unsafe {
            context.CopySubresourceRegion(&self.readback, 0, 0, 0, 0, frame, 0, Some(&region));
            context.Flush();
        }
        self.pending_patch.set(Some((width, height)));
    }
}

/// 以游標座標為中心的小塊起點，夾在幀的該邊之內。
fn patch_origin(centre: f32, extent: u32) -> u32 {
    let half = PATCH_SIDE as f32 / 2.0;
    (centre - half).max(0.0).min(extent.saturating_sub(PATCH_SIDE) as f32) as u32
}

/// 帶遲滯的光暗判斷：原本光亮就看是否仍高過較低門檻，原本暗就看是否高過
/// 較高門檻。
fn resolve_light(was_light: bool, mean: f32) -> bool {
    if was_light { mean > BRIGHTEN_BELOW } else { mean > DARKEN_ABOVE }
}

/// 一個像素的光亮程度（0 至 1；BGRA，顏色已乘其覆蓋率：半透明像素按其透出
/// 的底色通常有多暗計，即貨車自己的螢幕）。
fn pixel_lightness(pixel: &[u8]) -> f32 {
    (0.0722 * f32::from(pixel[0]) + 0.7152 * f32::from(pixel[1]) + 0.2126 * f32::from(pixel[2])) / 255.0
}

// ---------------------------------------------------------------------------
// 紋理建立
// ---------------------------------------------------------------------------

/// 本模組紋理共用的 BGRA 描述（單層、單張、無多重採樣）；`staging` 為真時
/// 是 CPU 可讀的暫存紋理，否則是 GPU 預設用途。
fn bgra_desc(width: u32, height: u32, staging: bool, bind_flags: u32, cpu_access: u32) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
        BindFlags: bind_flags,
        CPUAccessFlags: cpu_access,
        MiscFlags: 0,
    }
}

/// 按描述在裝置上建立紋理（不帶初始資料）。
fn create_bgra_texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut texture = None;
    // SAFETY: 主機活著的裝置；描述是本地變數。
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture))? };
    texture.ok_or_else(windows::core::Error::empty)
}

/// 保留頁面幀原樣的紋理：與共享幀同大小同格式，只屬我們。
fn make_clean_copy(gpu: &Gpu, shared: &SharedFrame) -> Result<ID3D11Texture2D> {
    let desc = bgra_desc(shared.width, shared.height, false, D3D11_BIND_SHADER_RESOURCE.0 as u32, 0);
    create_bgra_texture(&gpu.device, &desc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_frame_arriving_early_waits_for_its_turn_and_still_goes_out() {
        let start = Instant::now();
        let pending = PendingFrame::new(start);
        // 第一幀立即送出。
        pending.offer(1);
        assert_eq!(publish_due(&pending, start, |_| true), Some(true));
        // 144 Hz 顯示器的下一幀，7 毫秒後到：太早，先等（例如動畫的最後一幀）……
        pending.offer(2);
        assert_eq!(publish_due(&pending, start + Duration::from_millis(7), |_| true), None);
        // ……到期就送出，即使之後再沒有更新的幀。
        let mut sent = None;
        assert_eq!(
            publish_due(&pending, start + DEFAULT_PERIOD, |&frame| {
                sent = Some(frame);
                true
            }),
            Some(true)
        );
        assert_eq!(sent, Some(2));
        assert_eq!(publish_due(&pending, start + DEFAULT_PERIOD * 3, |_| true), None);
    }

    #[test]
    fn a_frame_the_game_was_busy_for_is_tried_again_unless_a_newer_came() {
        let start = Instant::now();
        let pending = PendingFrame::new(start);
        pending.offer(1);
        assert_eq!(publish_due(&pending, start, |_| false), Some(false));
        // 仍在等待，下次嘗試就送出。
        assert_eq!(publish_due(&pending, start, |&frame| frame == 1), Some(true));
        // 再忙一次，但期間有更新的幀到：等更新的那幀，忙的那幀釋放。
        pending.offer(2);
        let later = start + DEFAULT_PERIOD;
        assert_eq!(
            publish_due(&pending, later, |_| {
                pending.offer(3);
                false
            }),
            Some(false)
        );
        assert_eq!(publish_due(&pending, later, |&frame| frame == 3), Some(true));
    }

    #[test]
    fn changing_the_frame_rate_keeps_the_waiting_frame_on_the_new_schedule() {
        let start = Instant::now();
        let pending = PendingFrame::new(start);
        pending.retime(period_for_rate(30), start);
        pending.offer(1);
        assert_eq!(publish_due(&pending, start, |_| true), Some(true));
        pending.offer(2);
        // 每秒三十幀：下一幀等約 33 毫秒，不是預設的 17。
        assert_eq!(publish_due(&pending, start + DEFAULT_PERIOD, |_| true), None);
        assert_eq!(publish_due(&pending, start + period_for_rate(30), |_| true), Some(true));
        // 有幀等待時切回六十：把它提前，不留在慢排程上。
        pending.retime(period_for_rate(30), start + period_for_rate(30));
        pending.offer(3);
        assert_eq!(publish_due(&pending, start + period_for_rate(30) * 2, |_| true), Some(true));
        pending.offer(4);
        pending.retime(DEFAULT_PERIOD, start + period_for_rate(30) * 2);
        assert_eq!(publish_due(&pending, start + period_for_rate(30) * 2 + DEFAULT_PERIOD, |_| true), Some(true));
    }

    #[test]
    fn stays_on_schedule_without_a_backlog_after_idling() {
        let start = Instant::now();
        let pending = PendingFrame::new(start);
        pending.offer(0);
        publish_due(&pending, start, |_| true);
        // 75 Hz 串流：幀按 60 Hz 格線送出。
        let mut published = 0;
        for i in 1..=75u32 {
            let now = start + Duration::from_micros(1_000_000 / 75 * u64::from(i));
            pending.offer(i);
            if publish_due(&pending, now, |_| true) == Some(true) {
                published += 1;
            }
        }
        assert!((58..=60).contains(&published), "{published} in a second");
        // 閒置一陣：下一幀立即送出，再下一幀等足一個間隔。
        let later = start + Duration::from_secs(3);
        pending.offer(100);
        assert_eq!(publish_due(&pending, later, |_| true), Some(true));
        pending.offer(101);
        assert_eq!(publish_due(&pending, later + DEFAULT_PERIOD / 2, |_| true), None);
        assert_eq!(publish_due(&pending, later + DEFAULT_PERIOD, |_| true), Some(true));
    }

    /// 從這部電腦 GPU 的幀讀游標底下：暗半邊讀出暗、光半邊讀出光、再回暗；
    /// 幀不必等它（複製後下一圈才讀）。
    #[test]
    fn reads_whether_whats_under_the_cursor_is_light() {
        use windows::Win32::Graphics::Direct3D11::D3D11_SUBRESOURCE_DATA;
        let gpu = Gpu::new(None).unwrap();
        let (width, height) = (400u32, 160u32);
        // 左半暗（20），右半光（235）。
        let pixels: Vec<u8> = (0..height)
            .flat_map(|_| (0..width).flat_map(|x| if x < width / 2 { [20, 20, 20, 255] } else { [235, 235, 235, 255] }))
            .collect();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let initial =
            D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: width * 4, SysMemSlicePitch: 0 };
        let mut frame = None;
        // SAFETY: 在測試自己的裝置上做普通 Direct3D 呼叫；描述與像素是本地變數。
        unsafe { gpu.device.CreateTexture2D(&desc, Some(&initial), Some(&mut frame)).unwrap() };
        let frame = frame.unwrap();
        let probe = BackdropProbe::new(&gpu.device).unwrap();
        // 每 PATCH_EVERY 一圈，如主機迴圈，每個位置停半秒。
        let over = |x: f32| {
            for _ in 0..10 {
                probe.advance(&gpu.context, &frame, x, 80.0, Instant::now());
                std::thread::sleep(PATCH_EVERY);
            }
            probe.is_light()
        };
        assert_eq!(over(100.0), Some(false), "over the dark half");
        assert_eq!(over(300.0), Some(true), "over the light half");
        assert_eq!(over(60.0), Some(false), "dark again");
        // 在幀的最角落：小塊夾在幀內。
        assert_eq!(over(399.0), Some(true));
    }

    /// 這種佈局防的死鎖（曾令主機掛起）：WGC 持裝置鎖交幀，主機發佈時複製
    /// 也要拿裝置鎖。這裡以互斥鎖代裝置鎖：「WGC」執行緒持鎖交幀，「主機」
    /// 執行緒拿鎖發佈。若信箱鎖跨著複製持有，兩邊會永遠互等。
    #[test]
    fn handing_frames_over_under_the_device_lock_never_deadlocks_with_publishing() {
        let device = Arc::new(Mutex::new(()));
        let pending = Arc::new(PendingFrame::new(Instant::now()));
        let (done, finished) = mpsc::channel();
        let capture = {
            let (device, pending, done) = (device.clone(), pending.clone(), done.clone());
            std::thread::spawn(move || {
                for frame in 0..20_000u32 {
                    let _device = device.lock().unwrap();
                    pending.offer(frame);
                }
                done.send("capture").unwrap();
            })
        };
        let host = std::thread::spawn(move || {
            // 每幀都到期：時鐘每圈前進一整個間隔。
            let mut now = Instant::now();
            for _ in 0..20_000 {
                now += DEFAULT_PERIOD;
                publish_due(&pending, now, |_| {
                    let _device = device.lock().unwrap();
                    true
                });
            }
            done.send("host").unwrap();
        });
        for _ in 0..2 {
            finished.recv_timeout(Duration::from_secs(20)).expect("capture and publishing deadlocked");
        }
        capture.join().unwrap();
        host.join().unwrap();
    }

    #[test]
    fn rate_and_light_inputs_are_clamped_at_the_edges() {
        assert_eq!(period_for_rate(0), Duration::from_micros(1_000_000));
        assert_eq!(period_for_rate(1), Duration::from_micros(1_000_000));
        assert_eq!(period_for_rate(30), Duration::from_micros(33_333));
        assert_eq!(period_for_rate(MAX_FPS), DEFAULT_PERIOD);
        assert_eq!(period_for_rate(MAX_FPS + 1), DEFAULT_PERIOD);
        assert_eq!(period_for_rate(u32::MAX), DEFAULT_PERIOD);
        assert_eq!(accepted_rate(30), 30);
        assert_eq!(accepted_rate(0), MAX_FPS);
        assert_eq!(accepted_rate(29), MAX_FPS);
        assert_eq!(accepted_rate(31), MAX_FPS);
        assert_eq!(accepted_rate(MAX_FPS), MAX_FPS);
        assert_eq!(repaint_gap(MAX_FPS), CURSOR_REPAINT_GAP);
        assert_eq!(repaint_gap(30), period_for_rate(30));
        assert_eq!(sanitized_light(f32::NAN), 1.0);
        assert_eq!(sanitized_light(f32::INFINITY), 1.0);
        assert_eq!(sanitized_light(f32::NEG_INFINITY), 1.0);
        assert_eq!(sanitized_light(2.0), 1.0);
        assert_eq!(sanitized_light(1.0), 1.0);
        assert_eq!(sanitized_light(-1.0), brightness::LEAST_LIGHT);
        assert_eq!(sanitized_light(brightness::LEAST_LIGHT), brightness::LEAST_LIGHT);
    }

    #[test]
    fn pixel_lightness_weights_each_channel() {
        assert_eq!(pixel_lightness(&[0, 0, 0, 255]), 0.0);
        assert!((pixel_lightness(&[255, 255, 255, 0]) - 1.0).abs() < 1e-6);
        assert!((pixel_lightness(&[255, 0, 0, 255]) - 0.0722).abs() < 1e-6);
        assert!((pixel_lightness(&[0, 255, 0, 255]) - 0.7152).abs() < 1e-6);
        assert!((pixel_lightness(&[0, 0, 255, 255]) - 0.2126).abs() < 1e-6);
    }

    #[test]
    fn light_judgement_holds_between_the_two_thresholds() {
        assert!(!resolve_light(false, DARKEN_ABOVE));
        assert!(resolve_light(false, DARKEN_ABOVE + 0.01));
        assert!(!resolve_light(true, BRIGHTEN_BELOW));
        assert!(resolve_light(true, BRIGHTEN_BELOW + 0.01));
        assert!(resolve_light(true, 0.5));
        assert!(!resolve_light(false, 0.5));
        assert!(!resolve_light(false, 0.0));
        assert!(resolve_light(true, 1.0));
    }

    #[test]
    fn patch_origin_stays_inside_the_frame() {
        assert_eq!(patch_origin(0.0, 400), 0);
        assert_eq!(patch_origin(12.0, 400), 0);
        assert_eq!(patch_origin(13.0, 400), 1);
        assert_eq!(patch_origin(200.0, 400), 188);
        assert_eq!(patch_origin(400.0, 400), 376);
        assert_eq!(patch_origin(10_000.0, 400), 376);
        assert_eq!(patch_origin(-50.0, 400), 0);
        assert_eq!(patch_origin(100.0, PATCH_SIDE), 0);
        assert_eq!(patch_origin(100.0, 10), 0);
        assert_eq!(patch_origin(100.0, 0), 0);
    }

    #[test]
    fn overlap_box_takes_the_smaller_side_each_way() {
        let box_ = overlap_box(1280, 720, 1280, 720);
        assert_eq!((box_.left, box_.top, box_.front, box_.right, box_.bottom, box_.back), (0, 0, 0, 1280, 720, 1));
        let box_ = overlap_box(1920, 600, 1280, 720);
        assert_eq!((box_.right, box_.bottom), (1280, 600));
        let box_ = overlap_box(0, 0, 1280, 720);
        assert_eq!((box_.right, box_.bottom), (0, 0));
    }

    #[test]
    fn offering_replaces_and_the_jitter_edge_counts_as_due() {
        let start = Instant::now();
        let pending = PendingFrame::new(start);
        assert_eq!(pending.offer(1), None);
        assert_eq!(pending.offer(2), Some(1));
        assert_eq!(publish_due(&pending, start, |&frame| frame == 2), Some(true));
        // 下一幀在一個間隔後到期；差一個容忍量以內已算到期，再多一微秒則未。
        pending.offer(3);
        let due = start + DEFAULT_PERIOD;
        assert_eq!(publish_due(&pending, due - DUE_TOLERANCE - Duration::from_micros(1), |_| true), None);
        assert_eq!(publish_due(&pending, due - DUE_TOLERANCE, |&frame| frame == 3), Some(true));
    }

    #[test]
    fn lengthening_the_period_keeps_the_current_due_time() {
        let start = Instant::now();
        let pending = PendingFrame::new(start);
        pending.offer(1);
        assert_eq!(publish_due(&pending, start, |_| true), Some(true));
        // 拉長到 30 fps 的間隔：等待中的幀仍按原到期時刻送出，不被推遲。
        pending.retime(period_for_rate(30), start);
        pending.offer(2);
        assert_eq!(publish_due(&pending, start + DEFAULT_PERIOD, |&frame| frame == 2), Some(true));
        // 其後才按慢排程走。
        pending.offer(3);
        assert_eq!(publish_due(&pending, start + DEFAULT_PERIOD * 2, |_| true), None);
        assert_eq!(publish_due(&pending, start + DEFAULT_PERIOD + period_for_rate(30), |&frame| frame == 3), Some(true));
    }

    #[test]
    fn publishing_an_empty_mailbox_never_calls_the_publisher() {
        let start = Instant::now();
        let pending = PendingFrame::<u32>::new(start);
        let called = Cell::new(false);
        assert_eq!(
            publish_due(&pending, start + Duration::from_secs(60), |_| {
                called.set(true);
                true
            }),
            None
        );
        assert!(!called.get());
    }
}
