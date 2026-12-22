//! 量度工具（只在測試時編譯）：遊戲把顯卡佔滿時，在顯卡上繪製的頁面幀率如何，
 //! 以及把瀏覽器的 GPU 排程優先級提高能否令頁面幀數回復、代價是遊戲慢多少。
//! 起因是一位玩家的日誌（RTX 4060，2026-11-09）：駕駛室頁面只有 5-15 fps，
//! 遊戲有 40-57 fps，而頁面幾乎不用處理器。
//!
//! 遊戲替身畫一遍昂貴的全屏像素運算，三幀排隊（如遊戲驅動的排隊方式），
//! 調校至每幀約 25 ms；頁面替身在離屏 WebView 裡（如駕駛室頁面），
//! 每個動畫幀以抗鋸齒畫大量三角形（像地圖那樣），並數自己的幀數。
//! 兩者跑在同一張顯卡上：預設的那張，或 `YESTPLAY_CONTENTION_GPU` 指定的那張。
//!
//! 2026-11-09 量度結果：在 RTX 4080 上完全沒有爭奪（不論優先級，頁面都是
//! 75 Hz 滿幀，遊戲 34 fps）。在 7950X 的 Radeon 上
//! （`YESTPLAY_CONTENTION_GPU=radeon`）：頁面獨自 32 fps，與遊戲並行跌至
//! 12 fps（即玩家所見的 5-15）；瀏覽器 GPU 優先級升至高於正常時頁面仍是
//! 12 fps（遊戲由 23 跌至 22），升至高時頁面 14 fps（遊戲 20）：
//! 提高優先級不是解法。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_SCHEDULINGPRIORITYCLASS, D3DKMT_SCHEDULINGPRIORITYCLASS_ABOVE_NORMAL, D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH,
    D3DKMT_SCHEDULINGPRIORITYCLASS_NORMAL, D3DKMTSetProcessSchedulingPriorityClass,
};
use windows::Win32::Foundation::{CloseHandle, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BUFFER_DESC, D3D11_CREATE_DEVICE_FLAG,
    D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
    D3D11CreateDevice, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11Query,
    ID3D11RenderTargetView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION};
use windows::core::{Interface, PCSTR, s};

use crate::webview::{OffscreenWebView, Stage};

/// 遊戲替身的全屏三角形頂點著色器：不用頂點緩衝，位置由頂點編號推出。
const FULLSCREEN_VS: &str = "float4 main(uint id : SV_VertexID) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}";

/// 遊戲替身的像素著色器：每像素跑 `steps` 步互相依賴的運算，步數即負載旋鈕。
const LOAD_PS: &str = "cbuffer Work : register(b0) { uint steps; uint3 pad; };
float4 main(float4 at : SV_Position) : SV_Target {
    float v = at.x * 0.001 + at.y * 0.002;
    for (uint i = 0; i < steps; i++) { v = frac(sin(v * 12.9898 + i) * 43758.5453); }
    return float4(v, v * 0.5, 1 - v, 1);
}";

/// 編譯一段 HLSL；失敗即 panic 並附編譯器訊息（量度工具，失敗無需優雅處理）。
fn build_shader(source: &str, entry: PCSTR, target: PCSTR) -> ID3DBlob {
    let mut code = None;
    let mut errors = None;
    // SAFETY: 原始碼在呼叫期間存活；兩個 blob 寫入本地變量。
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            None,
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if compiled.is_err() {
        // SAFETY: 錯誤 blob 自己的緩衝區，在 blob 存活期間有效。
        let message = errors.map(|e| unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize()))
                .into_owned()
        });
        panic!("shader: {message:?}");
    }
    code.unwrap()
}

/// blob 內容的位元組切片。
fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: blob 自己的緩衝區，在 blob 存活期間有效。
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }
}

/// 遊戲替身：1920x1080 全屏一遍、每像素 `steps` 步運算，一幀一遍，
/// 每幀都等它完成（遊戲的幀一幀接一幀），並數幀數。
struct LoadStandIn {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    target: ID3D11RenderTargetView,
    vertex_shader: ID3D11VertexShader,
    pixel_shader: ID3D11PixelShader,
    work_buffer: ID3D11Buffer,
    /// 每幀一個完成查詢，共三個：一幀只等三幀之前的那幀（如遊戲的幀排隊）。
    done_queries: [ID3D11Query; 3],
    next_query: std::cell::Cell<usize>,
}

/// 列舉全部顯示適配器，逐個交給 `pick`，它回傳值即停下並回傳該值。
fn scan_adapters<T>(mut pick: impl FnMut(IDXGIAdapter1, LUID, String) -> Option<T>) -> Option<T> {
    // SAFETY: 純 DXGI 呼叫；描述結構是本地變量。
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            let desc = adapter.GetDesc1().ok()?;
            let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned();
            if let Some(found) = pick(adapter, desc.AdapterLuid, name) {
                return Some(found);
            }
            index += 1;
        }
    }
    None
}

/// 名稱含有 `named` 的適配器（`YESTPLAY_CONTENTION_GPU` 指定）及其 LUID；
/// 沒有指定則回傳空，表示用預設適配器。
fn find_adapter(named: Option<&str>) -> Option<(IDXGIAdapter1, LUID, String)> {
    let named = named?.to_lowercase();
    scan_adapters(|adapter, luid, name| {
        name.to_lowercase().contains(&named).then_some((adapter, luid, name))
    })
}

/// 按 LUID 重新找出適配器（遊戲執行緒要自己的一份適配器物件）。
fn adapter_by_luid(wanted: LUID) -> Option<IDXGIAdapter1> {
    scan_adapters(|adapter, luid, _| {
        (luid.LowPart == wanted.LowPart && luid.HighPart == wanted.HighPart).then_some(adapter)
    })
}

impl LoadStandIn {
    fn new(on: Option<IDXGIAdapter1>) -> LoadStandIn {
        let (mut device, mut context) = (None, None);
        let kind = if on.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
        // SAFETY: 對測試自家裝置的純 Direct3D 11 呼叫；每個描述結構都是本地變量。
        unsafe {
            D3D11CreateDevice(
                on.map(|adapter| adapter.cast::<windows::Win32::Graphics::Dxgi::IDXGIAdapter>().unwrap()).as_ref(),
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .unwrap();
            let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device.unwrap(), context.unwrap());
            let desc = D3D11_TEXTURE2D_DESC {
                Width: 1920,
                Height: 1080,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut texture: Option<ID3D11Texture2D> = None;
            device.CreateTexture2D(&desc, None, Some(&mut texture)).unwrap();
            let mut target = None;
            device.CreateRenderTargetView(&texture.unwrap(), None, Some(&mut target)).unwrap();
            let vs_code = build_shader(FULLSCREEN_VS, s!("main"), s!("vs_5_0"));
            let ps_code = build_shader(LOAD_PS, s!("main"), s!("ps_5_0"));
            let (mut vs, mut ps) = (None, None);
            device.CreateVertexShader(blob_bytes(&vs_code), None, Some(&mut vs)).unwrap();
            device.CreatePixelShader(blob_bytes(&ps_code), None, Some(&mut ps)).unwrap();
            let mut work = None;
            let buffer = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            device.CreateBuffer(&buffer, None, Some(&mut work)).unwrap();
            let make_query = || {
                let mut done = None;
                device
                    .CreateQuery(&D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 }, Some(&mut done))
                    .unwrap();
                done.unwrap()
            };
            let done_queries = [make_query(), make_query(), make_query()];
            LoadStandIn {
                device,
                context,
                target: target.unwrap(),
                vertex_shader: vs.unwrap(),
                pixel_shader: ps.unwrap(),
                work_buffer: work.unwrap(),
                done_queries,
                next_query: std::cell::Cell::new(0),
            }
        }
    }

    /// 畫一幀（每像素 `steps` 步）並等它完成；`queued` 時只等三幀之前的那幀。
    /// 回傳這一幀花了多久。
    fn draw_frame(&self, steps: u32, queued: bool) -> Duration {
        let started = Instant::now();
        // SAFETY: 測試自家的裝置與資源；常數是本地變量，複製進緩衝區。
        unsafe {
            let work = [steps, 0, 0, 0];
            self.context.UpdateSubresource(&self.work_buffer, 0, None, work.as_ptr().cast(), 0, 0);
            self.context.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            self.context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: 1920.0,
                Height: 1080.0,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            self.context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vertex_shader, None);
            self.context.PSSetShader(&self.pixel_shader, None);
            self.context.PSSetConstantBuffers(0, Some(&[Some(self.work_buffer.clone())]));
            self.context.Draw(3, 0);
            let at = self.next_query.get();
            self.next_query.set((at + 1) % 3);
            self.context.End(&self.done_queries[at]);
            self.context.Flush();
            // 等這一幀（`queued` 時等三者中最舊的那幀，此刻正好輪到它完成）。
            let wait = if queued { (at + 1) % 3 } else { at };
            let mut finished = 0u32;
            while self.context.GetData(&self.done_queries[wait], Some((&mut finished as *mut u32).cast()), 4, 0)
                != Ok(())
                || finished == 0
            {
                std::thread::sleep(Duration::from_micros(200));
            }
        }
        let _ = &self.device;
        started.elapsed()
    }
}

/// 頁面替身：每個動畫幀以抗鋸齒畫大量三角形，幀數記在 `window.frames`。
const TRIANGLE_PAGE: &str = r#"<!doctype html><body style="margin:0;background:#111"><canvas id=c width=1040 height=560></canvas><script>
const gl = document.getElementById('c').getContext('webgl', { antialias: true });
const vs = gl.createShader(gl.VERTEX_SHADER);
gl.shaderSource(vs, 'attribute vec2 p; uniform float t; void main() { gl_Position = vec4(p.x + 0.02 * sin(t + p.y * 9.0), p.y, 0.0, 1.0); }');
gl.compileShader(vs);
const fs = gl.createShader(gl.FRAGMENT_SHADER);
gl.shaderSource(fs, 'precision mediump float; void main() { gl_FragColor = vec4(0.3, 0.6, 0.9, 0.5); }');
gl.compileShader(fs);
const prog = gl.createProgram(); gl.attachShader(prog, vs); gl.attachShader(prog, fs); gl.linkProgram(prog); gl.useProgram(prog);
const n = 60000; const data = new Float32Array(n * 6);
for (let i = 0; i < n; i++) { const x = Math.random() * 2 - 1, y = Math.random() * 2 - 1;
  data.set([x, y, x + 0.03, y, x, y + 0.05], i * 6); }
const buf = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, buf); gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
const at = gl.getAttribLocation(prog, 'p'); gl.enableVertexAttribArray(at); gl.vertexAttribPointer(at, 2, gl.FLOAT, false, 0, 0);
const t = gl.getUniformLocation(prog, 't');
gl.enable(gl.BLEND); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
window.frames = 0;
function draw(now) { window.frames++; gl.clearColor(0.05, 0.05, 0.06, 1); gl.clear(gl.COLOR_BUFFER_BIT);
  gl.uniform1f(t, now / 500); for (let k = 0; k < 4; k++) gl.drawArrays(gl.TRIANGLES, 0, n * 3); requestAnimationFrame(draw); }
requestAnimationFrame(draw);
</script>"#;

/// 頁面至今數到的幀數。
fn read_page_frames(view: &OffscreenWebView) -> u64 {
    view.evaluate("window.frames").ok().and_then(|frames| frames.parse().ok()).unwrap_or(0)
}

/// 泵送本執行緒的訊息 `seconds` 秒（頁面的工作經訊息到達）。
fn pump_messages(seconds: f64) {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};
    let until = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < until {
        let mut msg = MSG::default();
        // SAFETY: 本執行緒自己的訊息佇列。
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// 本測試瀏覽器的全部 WebView2 程序（瀏覽器本身及它以下的一切）。
fn browser_tree_pids() -> Vec<u32> {
    let mut table: Vec<(u32, u32)> = Vec::new();
    // SAFETY: 程序清單快照，以呼叫要求的結構大小逐項走訪，走完關閉。
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            table.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    let mut found: Vec<u32> = crate::webview::host_browsers();
    let mut at = 0;
    while at < found.len() {
        let parent = found[at];
        for &(pid, of) in &table {
            if of == parent && !found.contains(&pid) {
                found.push(pid);
            }
        }
        at += 1;
    }
    found
}

/// 把 `pids` 全部程序的 GPU 排程優先級設為 `class`；回傳成功了多少個。
fn apply_priority(pids: &[u32], class: D3DKMT_SCHEDULINGPRIORITYCLASS) -> usize {
    pids.iter()
        .filter(|&&pid| {
            // SAFETY: 以設定 GPU 優先級為目的開啟控制代碼，用完關閉。
            unsafe {
                let Ok(process) = OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                else {
                    return false;
                };
                let status = D3DKMTSetProcessSchedulingPriorityClass(process, class);
                let _ = CloseHandle(process);
                status.is_ok()
            }
        })
        .count()
}

/// 遊戲替身執行緒與主測試之間的共享狀態。
struct GameThread {
    /// 是否正在畫幀（量度階段開關）。
    running: Arc<AtomicBool>,
    /// 至今畫完的幀數。
    frames: Arc<AtomicU64>,
    /// 調校出的每像素步數；調校完成前為 0。
    steps: Arc<AtomicU32>,
    /// 測試結束，執行緒退出。
    stop: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

/// 啟動遊戲替身執行緒：先在指定適配器（`luid`，空則預設）上調校至每幀約
/// 25 ms（獨自約 40 fps），之後按 `running` 開關畫幀。
fn spawn_game_thread(luid: Option<LUID>) -> GameThread {
    let running = Arc::new(AtomicBool::new(false));
    let frames = Arc::new(AtomicU64::new(0));
    let steps = Arc::new(AtomicU32::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let handle = {
        let (running, frames, steps, stop) = (running.clone(), frames.clone(), steps.clone(), stop.clone());
        std::thread::spawn(move || {
            let on = luid.and_then(adapter_by_luid);
            let game = LoadStandIn::new(on);
            // 調校：找出令每幀約 25 ms 的每像素步數（取三幀中最快者估計，
            // 每輪放大倍數夾在 1.2 至 8 倍之間，避免過衝）。
            let mut work = 64u32;
            loop {
                let took = (0..3).map(|_| game.draw_frame(work, false)).min().unwrap();
                if took >= Duration::from_millis(25) || work > 1 << 20 {
                    break;
                }
                work = (f64::from(work) * (25.0 / took.as_secs_f64().max(0.0005) / 1000.0).clamp(1.2, 8.0)) as u32;
            }
            steps.store(work, Ordering::Release);
            while !stop.load(Ordering::Acquire) {
                if running.load(Ordering::Acquire) {
                    game.draw_frame(work, true);
                    frames.fetch_add(1, Ordering::Relaxed);
                } else {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        })
    };
    GameThread { running, frames, steps, stop, handle }
}

#[test]
#[ignore = "measures this PC's graphics card for a minute or so"]
fn a_page_beside_a_game_that_keeps_the_card_busy() {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    // SAFETY: 本測試執行緒上的 COM，只初始化一次，在任何使用之前。
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };

    // 兩者同一張顯卡：`YESTPLAY_CONTENTION_GPU` 指定的（`radeon`：弱的那張），否則預設。
    let named = std::env::var("YESTPLAY_CONTENTION_GPU").ok();
    let chosen = find_adapter(named.as_deref());
    if let Some((_, luid, name)) = &chosen {
        println!("on {name}");
        crate::webview::draw_on(Some(crate::graphics::browser_argument(*luid)));
    }
    let luid = chosen.as_ref().map(|(_, luid, _)| *luid);
    let game = spawn_game_thread(luid);
    while game.steps.load(Ordering::Acquire) == 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("the game stand-in: {} steps a pixel for about 25 ms a frame", game.steps.load(Ordering::Acquire));

    let root = std::env::temp_dir().join(format!("yestplay-contention-{}", std::process::id()));
    let stage = Stage::new(1040, 560).unwrap();
    let view = OffscreenWebView::new(&stage, 1040, 560, &root.join("profile")).unwrap();
    stage.add(&view, false).unwrap();
    view.navigate_to_string(TRIANGLE_PAGE).unwrap();
    pump_messages(3.0);

    // 每個階段 6 秒：量頁面與遊戲在該階段的幀率（先熱身 1 秒不計）。
    let measure = |name: &str, with_game: bool| {
        game.running.store(with_game, Ordering::Release);
        pump_messages(1.0);
        let (page0, game0, at) = (read_page_frames(&view), game.frames.load(Ordering::Relaxed), Instant::now());
        pump_messages(6.0);
        let seconds = at.elapsed().as_secs_f64();
        let page = (read_page_frames(&view) - page0) as f64 / seconds;
        let game_fps = (game.frames.load(Ordering::Relaxed) - game0) as f64 / seconds;
        println!("{name}: the page {page:.0} frames a second, the game {game_fps:.0}");
        game.running.store(false, Ordering::Release);
    };
    measure("the page alone", false);
    let game_alone = {
        game.running.store(true, Ordering::Release);
        let start = game.frames.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_secs(4));
        game.running.store(false, Ordering::Release);
        (game.frames.load(Ordering::Relaxed) - start) as f64 / 4.0
    };
    println!("the game alone: {game_alone:.0} frames a second");
    measure("both, the browser's GPU priority normal", true);
    let browsers = browser_tree_pids();
    for (name, class) in [
        ("above normal", D3DKMT_SCHEDULINGPRIORITYCLASS_ABOVE_NORMAL),
        ("high", D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH),
        ("normal again", D3DKMT_SCHEDULINGPRIORITYCLASS_NORMAL),
    ] {
        let took = apply_priority(&browsers, class);
        measure(
            &format!("both, the browser's GPU priority {name} ({took} of {} processes took it)", browsers.len()),
            true,
        );
    }
    game.stop.store(true, Ordering::Release);
    game.handle.join().unwrap();
}
