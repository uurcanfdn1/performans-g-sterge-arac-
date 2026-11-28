//! Real application Present rate from a private, real-time Windows ETW session.
//! This measures app submissions, not the compositor's displayed frame rate.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::System::Diagnostics::Etw::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{GUID, PCWSTR, PWSTR};

const DXGI: GUID = GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9);
const D3D9: GUID = GUID::from_u128(0x783aca0a_790e_4d7f_8451_aa850511c6b9);
const TICKS_PER_SECOND: i64 = 10_000_000;
const STALE: i64 = 3 * TICKS_PER_SECOND;
const RETRY: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Samples {
    pid: u32,
    since: i64,
    chains: HashMap<(bool, u64), VecDeque<i64>>,
}

impl Samples {
    fn target(&mut self, pid: u32) {
        if self.pid != pid {
            self.pid = pid;
            self.since = filetime_now();
            self.chains.clear();
        }
    }

    fn add(&mut self, pid: u32, dxgi: bool, chain: u64, ts: i64) {
        if pid == 0 || pid != self.pid || ts < self.since {
            return;
        }
        // Bound the amount of state, even if an application creates many chains.
        if !self.chains.contains_key(&(dxgi, chain)) && self.chains.len() >= 32 {
            if let Some(oldest) = self
                .chains
                .iter()
                .min_by_key(|(_, q)| q.back().copied().unwrap_or(0))
                .map(|(k, _)| *k)
            {
                self.chains.remove(&oldest);
            }
        }
        let q = self.chains.entry((dxgi, chain)).or_default();
        if q.back().is_some_and(|last| ts <= *last) {
            return;
        }
        q.push_back(ts);
        while q.len() > 4096
            || q.front()
                .is_some_and(|first| ts - *first > TICKS_PER_SECOND)
        {
            q.pop_front();
        }
    }

    fn rate(&self) -> Option<(f32, f32)> {
        let now = filetime_now();
        // Pick a single active swap chain; summing chains can double-count frames.
        self.chains
            .values()
            .filter_map(|q| {
                let first = *q.front()?;
                let last = *q.back()?;
                let span = last - first;
                if span < TICKS_PER_SECOND / 4
                    || now - last > STALE
                    || last > now + TICKS_PER_SECOND
                {
                    return None;
                }
                let fps = (q.len() - 1) as f64 * TICKS_PER_SECOND as f64 / span as f64;
                if !fps.is_finite() || fps <= 0.0 {
                    return None;
                }
                Some((fps as f32, (1000.0 / fps) as f32))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }
}

fn filetime_now() -> i64 {
    // ProcessTrace converts QPC timestamps to FILETIME unless RAW_TIMESTAMP is set.
    const UNIX_EPOCH_FILETIME: i64 = 116_444_736_000_000_000;
    UNIX_EPOCH_FILETIME
        + SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .saturating_div(100) as i64
}

fn foreground_pid() -> u32 {
    let mut pid = 0;
    unsafe {
        let hwnd = GetForegroundWindow();
        if !hwnd.0.is_null() {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
    }
    if pid == std::process::id() { 0 } else { pid }
}

unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
    let Some(record) = (unsafe { record.as_ref() }) else {
        return;
    };
    let h = &record.EventHeader;
    let dxgi = h.ProviderId == DXGI;
    if !(dxgi && matches!(h.EventDescriptor.Id, 42 | 55)
        || h.ProviderId == D3D9 && h.EventDescriptor.Id == 1)
    {
        return;
    }

    // The manifest for each of these Present_Start events starts with a
    // swap-chain pointer and a u32 Flags field. The header defines pointer size.
    let width = if u32::from(h.Flags) & EVENT_HEADER_FLAG_32_BIT_HEADER != 0 {
        4
    } else if u32::from(h.Flags) & EVENT_HEADER_FLAG_64_BIT_HEADER != 0 {
        8
    } else {
        std::mem::size_of::<usize>()
    };
    if record.UserData.is_null() || usize::from(record.UserDataLength) < width + 4 {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(record.UserData.cast::<u8>(), width + 4) };
    let mut pointer = [0u8; 8];
    pointer[..width].copy_from_slice(&bytes[..width]);
    let chain = u64::from_le_bytes(pointer);
    let mut flag_bytes = [0u8; 4];
    flag_bytes.copy_from_slice(&bytes[width..width + 4]);
    // DXGI_PRESENT_TEST checks status without submitting a new frame.
    if chain == 0 || dxgi && u32::from_le_bytes(flag_bytes) & 1 != 0 {
        return;
    }

    let Some(samples) = (unsafe { record.UserContext.cast::<Mutex<Samples>>().as_ref() }) else {
        return;
    };
    if let Ok(mut samples) = samples.lock() {
        samples.add(h.ProcessId, dxgi, chain, h.TimeStamp);
    }
}

// StartTrace requires a naturally aligned properties buffer with inline name
// storage. Using a repr(C) struct avoids casting an unaligned Vec<u8>.
#[repr(C)]
struct TraceProperties {
    props: EVENT_TRACE_PROPERTIES,
    name: [u16; 128],
}

impl TraceProperties {
    fn new(name: &[u16]) -> Self {
        let mut result = Self {
            props: EVENT_TRACE_PROPERTIES::default(),
            name: [0; 128],
        };
        result.name[..name.len()].copy_from_slice(name);
        result.props.Wnode.BufferSize = std::mem::size_of::<Self>() as u32;
        result.props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        result.props.Wnode.ClientContext = 1; // QPC
        result.props.BufferSize = 64; // KiB
        result.props.MinimumBuffers = 2;
        result.props.MaximumBuffers = 32;
        result.props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        result.props.FlushTimer = 1;
        result.props.LoggerNameOffset = std::mem::offset_of!(Self, name) as u32;
        result
    }
}

struct Session {
    handle: CONTROLTRACE_HANDLE,
    name: Vec<u16>,
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut props = TraceProperties::new(&self.name);
        // Only ever stop the session whose StartTrace call succeeded.
        unsafe {
            let _ = ControlTraceW(
                self.handle,
                PCWSTR(self.name.as_ptr()),
                &mut props.props,
                EVENT_TRACE_CONTROL_STOP,
            );
        }
    }
}

fn trace(samples: Arc<Mutex<Samples>>, stop: mpsc::Receiver<()>) {
    // A unique name avoids taking over another application's ETW session.
    let name: Vec<u16> = format!(
        "PerformansIzleyici-FPS-{}-{}",
        std::process::id(),
        filetime_now()
    )
    .encode_utf16()
    .chain(std::iter::once(0))
    .collect();
    let mut props = TraceProperties::new(&name);
    let mut handle = CONTROLTRACE_HANDLE::default();
    let status = unsafe { StartTraceW(&mut handle, PCWSTR(name.as_ptr()), &mut props.props) };
    if status.0 != 0 {
        return;
    }
    let session = Session { handle, name };
    if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        return;
    }

    // Both manifests use Events keyword 0x2. Level 0 events are included.
    let enabled = |provider: &GUID| unsafe {
        EnableTraceEx2(
            session.handle,
            provider,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
            TRACE_LEVEL_INFORMATION as u8,
            0x2,
            0,
            0,
            None,
        )
        .0 == 0
    };
    let dxgi_enabled = enabled(&DXGI);
    let d3d9_enabled = enabled(&D3D9);
    if !dxgi_enabled && !d3d9_enabled {
        return;
    }

    let mut logfile = EVENT_TRACE_LOGFILEW::default();
    // OpenTrace accepts a mutable name pointer. Keep its backing storage
    // alive throughout ProcessTrace; never modify it while consuming.
    let mut logger_name = session.name.clone();
    logfile.LoggerName = PWSTR(logger_name.as_mut_ptr());
    logfile.Anonymous1.ProcessTraceMode =
        PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
    logfile.Anonymous2.EventRecordCallback = Some(on_event);
    logfile.Context = Arc::as_ptr(&samples) as *mut _;
    let consumer = unsafe { OpenTraceW(&mut logfile) };
    if consumer.Value == u64::MAX {
        return;
    }

    let reader = thread::Builder::new()
        .name("fps-etw-reader".into())
        .spawn(move || unsafe {
            let _ = ProcessTrace(&[consumer], None, None);
        });
    if let Ok(reader) = reader {
        while !reader.is_finished() {
            match stop.recv_timeout(Duration::from_millis(200)) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                _ => break,
            }
        }
        // Stop our session, then cancel any outstanding real-time read.
        // CloseTrace may return ERROR_CTX_CLOSE_PENDING while ProcessTrace
        // is still unwinding; joining keeps the callback context alive.
        drop(session);
        unsafe {
            let _ = CloseTrace(consumer);
        }
        let _ = reader.join();
    } else {
        unsafe {
            let _ = CloseTrace(consumer);
        }
        drop(session);
    }
    if let Ok(mut data) = samples.lock() {
        data.chains.clear();
    }
}

struct Worker {
    stop: Option<mpsc::Sender<()>>,
    thread: JoinHandle<()>,
    samples: Arc<Mutex<Samples>>,
}

impl Worker {
    fn request_stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

pub struct FpsSampler {
    worker: Option<Worker>,
    retry_at: Option<Instant>,
}

impl FpsSampler {
    pub fn new() -> Self {
        Self {
            worker: None,
            retry_at: None,
        }
    }

    pub fn sample(&mut self, enabled: bool) -> Option<(f32, f32)> {
        if self.worker.as_ref().is_some_and(|w| w.thread.is_finished()) {
            if let Some(worker) = self.worker.take() {
                let was_stopping = worker.stop.is_none();
                let _ = worker.thread.join();
                self.retry_at = if was_stopping {
                    None
                } else {
                    Some(Instant::now() + RETRY)
                };
            }
        }

        if !enabled {
            if let Some(worker) = &mut self.worker {
                worker.request_stop();
            }
            self.retry_at = None;
            return None;
        }

        let pid = foreground_pid();
        if self.worker.is_none() && self.retry_at.is_none_or(|at| Instant::now() >= at) {
            let samples = Arc::new(Mutex::new(Samples::default()));
            if let Ok(mut data) = samples.lock() {
                data.target(pid);
            }
            let (tx, rx) = mpsc::channel();
            let shared = Arc::clone(&samples);
            match thread::Builder::new()
                .name("fps-etw-control".into())
                .spawn(move || trace(shared, rx))
            {
                Ok(thread) => {
                    self.worker = Some(Worker {
                        stop: Some(tx),
                        thread,
                        samples,
                    })
                }
                Err(_) => self.retry_at = Some(Instant::now() + RETRY),
            }
        }

        let worker = self.worker.as_ref()?;
        worker.stop.as_ref()?;
        // Never wait on the ETW callback from the UI update thread.
        let mut data = worker.samples.try_lock().ok()?;
        data.target(pid);
        data.rate()
    }
}

impl Drop for FpsSampler {
    fn drop(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.request_stop();
            // Ensure our trace is stopped before a normal process exit.
            let _ = worker.thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_filters_other_processes_and_stale_samples() {
        let now = filetime_now();
        let mut data = Samples { pid: 123, since: now - TICKS_PER_SECOND, ..Default::default() };
        for i in 0..61 {
            data.add(123, true, 10, now - TICKS_PER_SECOND + i * TICKS_PER_SECOND / 60);
            data.add(999, true, 20, now - TICKS_PER_SECOND + i * TICKS_PER_SECOND / 60);
        }
        let (fps, ms) = data.rate().unwrap();
        assert!((fps - 60.0).abs() < 0.01);
        assert!((ms - 16.667).abs() < 0.02);
        assert_eq!(data.chains.len(), 1);
        data.target(456);
        assert!(data.rate().is_none());
    }
}
