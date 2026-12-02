//! Continuous capture of one window with Windows Graphics Capture.
//! Works while the window is covered by others; minimized windows produce no new frames.
use crate::image::{scale_to_max, Frame};
use crate::winlist::hwnd;
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::core::{Interface, IInspectable};

/// Milliseconds since the first call in this process, plus one (monotonic). Never 0, so
/// `wait_newer(0, ..)` always means "any frame".
pub fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Longest side of the frames kept for `clip`.
const CLIP_MAX_PX: u32 = 960;

#[derive(Default)]
struct Shared {
    latest: Option<Frame>,
    ring: VecDeque<Frame>,
    last_copy_ms: Option<u64>,
    last_ring_ms: Option<u64>,
}

struct Inner {
    shared: Mutex<Shared>,
    cond: Condvar,
    closed: AtomicBool,
}

pub struct Capture {
    inner: Arc<Inner>,
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    stop: Arc<AtomicBool>,
}

/// The WinRT Direct3D device wraps a free-threaded (agile) D3D11 device, so moving it into the
/// free-threaded frame callback is sound; windows-rs just does not mark the projection `Send`.
struct AgileDevice(IDirect3DDevice);
unsafe impl Send for AgileDevice {}
unsafe impl Sync for AgileDevice {}
impl AgileDevice {
    // a method (not `.0`) so closures capture the whole wrapper, not the inner field
    fn get(&self) -> &IDirect3DDevice {
        &self.0
    }
}

struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    /// GPU-side copy of the newest frame not yet read back: (texture, tex w, tex h).
    held: Option<(ID3D11Texture2D, u32, u32)>,
    /// (time, content w, content h) of the held frame, if it was not read back yet.
    pending: Option<(u64, u32, u32)>,
}

/// Settings of one capture, shared by the frame callback and the reader thread.
struct Rates {
    copy_every: u64,
    ring_every: u64,
    ring_len: usize,
}

fn d3d_device() -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice)> {
    unsafe {
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .context("D3D11CreateDevice")?;
        let device: ID3D11Device = device.context("no D3D11 device")?;
        let context = context.context("no D3D11 context")?;
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }
        let dxgi: IDXGIDevice = device.cast()?;
        let winrt: IInspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?;
        Ok((device, context, winrt.cast()?))
    }
}

impl Gpu {
    /// Keep a GPU copy of `tex` (cheap, no CPU readback) as the pending frame.
    fn hold(&mut self, tex: &ID3D11Texture2D, t: u64, cw: u32, ch: u32) -> Result<()> {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut desc);
            if !matches!(&self.held, Some((_, w, h)) if *w == desc.Width && *h == desc.Height) {
                let hd = D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: 0,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                    MipLevels: 1,
                    ArraySize: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..desc
                };
                let mut ht = None;
                self.device.CreateTexture2D(&hd, None, Some(&mut ht))?;
                self.held = Some((ht.context("held texture")?, desc.Width, desc.Height));
            }
            self.context.CopyResource(&self.held.as_ref().unwrap().0, tex);
            self.pending = Some((t, cw, ch));
            Ok(())
        }
    }

    /// Read the pending frame back to the CPU and publish it.
    fn publish(&mut self, inner: &Inner, rates: &Rates) {
        let Some((t, cw, ch)) = self.pending.take() else { return };
        let Some(held) = self.held.as_ref().map(|h| h.0.clone()) else { return };
        let Ok((w, h, mut bgra)) = self.read(&held) else { return };
        // the texture can be larger than the content (pool not yet recreated): crop
        let (cw, ch) = (cw.min(w), ch.min(h));
        if cw != w || ch != h {
            let mut out = Vec::with_capacity((cw * ch * 4) as usize);
            for y in 0..ch as usize {
                out.extend_from_slice(&bgra[y * w as usize * 4..(y * w as usize + cw as usize) * 4]);
            }
            bgra = out;
        }
        let f = Frame { t_ms: t, w: cw, h: ch, bgra: Arc::new(bgra) };
        let mut s = inner.shared.lock().unwrap();
        s.last_copy_ms = Some(now_ms());
        if s.last_ring_ms.is_none_or(|l| t >= l + rates.ring_every) {
            s.last_ring_ms = Some(t);
            s.ring.push_back(scale_to_max(&f, CLIP_MAX_PX));
            while s.ring.len() > rates.ring_len {
                s.ring.pop_front();
            }
        }
        s.latest = Some(f);
        inner.cond.notify_all();
    }

    /// Copy a GPU texture to a CPU BGRA buffer (rows packed, no padding).
    fn read(&mut self, tex: &ID3D11Texture2D) -> Result<(u32, u32, Vec<u8>)> {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut desc);
            let (w, h) = (desc.Width, desc.Height);
            if !matches!(&self.staging, Some((_, sw, sh)) if *sw == w && *sh == h) {
                let sd = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut st = None;
                self.device.CreateTexture2D(&sd, None, Some(&mut st))?;
                self.staging = Some((st.context("staging texture")?, w, h));
            }
            let st = &self.staging.as_ref().unwrap().0;
            self.context.CopyResource(st, tex);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(st, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let row = (w * 4) as usize;
            let mut out = vec![0u8; row * h as usize];
            for y in 0..h as usize {
                let src = std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), row);
                out[y * row..(y + 1) * row].copy_from_slice(src);
            }
            self.context.Unmap(st, 0);
            Ok((w, h, out))
        }
    }
}

impl Capture {
    /// Start capturing `hwnd`. At most `fps` frames per second are copied to the CPU; the clip ring keeps
    /// `clip_fps * clip_seconds` frames scaled to at most 960 px.
    pub fn start(window: isize, fps: u32, clip_fps: u32, clip_seconds: u32) -> Result<Capture> {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem =
            unsafe { interop.CreateForWindow(hwnd(window)) }.context("esta janela não pode ser capturada")?;
        let (device, context, winrt_device) = d3d_device()?;
        let size = item.Size()?;
        let pool =
            Direct3D11CaptureFramePool::CreateFreeThreaded(&winrt_device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
        let inner = Arc::new(Inner { shared: Mutex::new(Shared::default()), cond: Condvar::new(), closed: AtomicBool::new(false) });

        let gpu = Arc::new(Mutex::new(Gpu { device, context, staging: None, held: None, pending: None }));
        let rates = Arc::new(Rates {
            copy_every: 1000 / fps.max(1) as u64,
            ring_every: 1000 / clip_fps.max(1) as u64,
            ring_len: (clip_fps * clip_seconds).max(1) as usize,
        });
        let last_size = Mutex::new(size);
        let inner_cb = inner.clone();
        let gpu_cb = gpu.clone();
        let rates_cb = rates.clone();
        let device_cb = AgileDevice(winrt_device.clone());
        pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |pool, _| {
            let Some(pool) = pool.as_ref() else { return Ok(()) };
            let frame = pool.TryGetNextFrame()?;
            let content = frame.ContentSize()?;
            {
                let mut ls = last_size.lock().unwrap();
                if content.Width != ls.Width || content.Height != ls.Height {
                    *ls = content;
                    // keep using this frame (cropped to what the texture holds): a window that then goes
                    // still sends no further frame, so dropping it would leave us blind
                    pool.Recreate(device_cb.get(), DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, content)?;
                }
            }
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            let tex: ID3D11Texture2D = unsafe { access.GetInterface()? };
            let mut g = gpu_cb.lock().unwrap();
            let t = now_ms(); // under the lock: frames are published in time order
            if g.hold(&tex, t, content.Width as u32, content.Height as u32).is_err() {
                return Ok(());
            }
            // read back now if the rate allows; otherwise the reader thread does it at the next slot,
            // so the last change of a window that then goes still is never lost
            let due = inner_cb.shared.lock().unwrap().last_copy_ms.is_none_or(|l| t >= l + rates_cb.copy_every);
            if due {
                g.publish(&inner_cb, &rates_cb);
            }
            Ok(())
        }))?;
        let inner_closed = inner.clone();
        item.Closed(&TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
            inner_closed.closed.store(true, Ordering::SeqCst);
            inner_closed.cond.notify_all();
            Ok(())
        }))?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        let _ = session.SetIsBorderRequired(false); // needs Windows 11; the yellow border stays on Windows 10
        session.StartCapture()?;
        let stop = Arc::new(AtomicBool::new(false));
        let (inner_r, stop_r) = (inner.clone(), stop.clone());
        std::thread::spawn(move || {
            let wnd = hwnd(window);
            while !stop_r.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(rates.copy_every.max(10)));
                if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(wnd)) }.as_bool() {
                    inner_r.closed.store(true, Ordering::SeqCst);
                    inner_r.cond.notify_all();
                    return;
                }
                gpu.lock().unwrap().publish(&inner_r, &rates);
            }
        });
        Ok(Capture { inner, session, pool, stop })
    }

    pub fn latest(&self) -> Option<Frame> {
        self.inner.shared.lock().unwrap().latest.clone()
    }

    /// First frame with `t_ms > after_ms`, waiting up to `timeout_ms`.
    pub fn wait_newer(&self, after_ms: u64, timeout_ms: u64) -> Option<Frame> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut s = self.inner.shared.lock().unwrap();
        loop {
            if let Some(f) = s.latest.as_ref().filter(|f| f.t_ms > after_ms) {
                return Some(f.clone());
            }
            if self.closed() {
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            s = self.inner.cond.wait_timeout(s, deadline - now).unwrap().0;
        }
    }

    /// `frames` evenly spaced frames from the last `seconds`, oldest first (fewer if the ring has fewer).
    pub fn clip(&self, seconds: u32, frames: u32) -> Vec<Frame> {
        let s = self.inner.shared.lock().unwrap();
        let since = now_ms().saturating_sub(seconds as u64 * 1000);
        let recent: Vec<&Frame> = s.ring.iter().filter(|f| f.t_ms >= since).collect();
        let n = frames.max(1) as usize;
        if recent.len() <= n {
            return recent.into_iter().cloned().collect();
        }
        (0..n).map(|i| recent[i * (recent.len() - 1) / (n - 1).max(1)].clone()).collect()
    }

    pub fn closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
