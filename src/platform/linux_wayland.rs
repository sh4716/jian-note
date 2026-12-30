//! Pure-Rust Linux Wayland platform adapter with built-in multi-tier background clipboard engine!
//!
//! Solves the classic Wayland background clipboard monitoring problem WITHOUT requiring `wl-paste`:
//!   Tier 1: Pure-Rust `ext-data-control-v1` (official Wayland standard: KWin 6 / Kylin V11 / UOS V25 / Mutter 48+ / wlroots 0.18+)
//!   Tier 2: Pure-Rust `zwlr-data-control-v1` (wlroots / kylin-wlcom / openKylin 2.0 / UOS Treeland / KWin 5.27+ / Sway / Hyprland)
//!   Tier 3: External `wl-paste --watch` / `wl-copy` fallback (if installed or bundled in app bin/)
//!   Tier 4: XWayland `$DISPLAY` XFixes bridge fallback (captures XWayland & compositor-bridged copies)
//!   Tier 5: Explicit transparent degradation notice + immediate sync on window focus / manual button

use crate::core::app_info::get_app_root;
use crate::core::clipboard_manager::ClipboardPayload;
use crate::core::database::ClipboardItem;
use crate::core::logger;
use crate::core::text_tools::strip_html_to_plain;
use crate::platform::linux_tray::{
    LinuxTrayHandle, play_linux_alert_sound, probe_portal_global_shortcuts, send_linux_notification,
};
use crate::platform::linux_x11::{X11ClipboardService, X11WriteData};
use crate::platform::{
    PlatformBackend, PlatformCapabilities, PlatformEvent, SharedClipDedup, encode_uri_list,
    has_password_manager_mime, normalize_image_to_png, parse_uri_list, prioritize_clipboard_mimes,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_offer_v1::{self, ZwlrDataControlOfferV1},
    zwlr_data_control_source_v1::{self, ZwlrDataControlSourceV1},
};

/// Private MIME marker attached to every selection we publish so our own Wayland
/// data-control watcher recognizes self-originated selections immediately and never
/// calls `offer.receive()` on itself (preventing self-trigger loops & event-loop deadlock).
const SELF_MARKER_MIME: &str = "application/x-jian-note-internal";

static ACTIVE_WL_WRITERS: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_WL_READERS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone)]
enum WaylandWriteData {
    Text(String),
    ImagePng(Vec<u8>),
    Files(Vec<String>),
}

impl WaylandWriteData {
    fn offered_mimes(&self) -> Vec<&'static str> {
        match self {
            WaylandWriteData::Text(_) => vec![
                SELF_MARKER_MIME,
                "text/plain;charset=utf-8",
                "UTF8_STRING",
                "text/plain",
            ],
            WaylandWriteData::ImagePng(_) => vec![SELF_MARKER_MIME, "image/png"],
            WaylandWriteData::Files(_) => vec![
                SELF_MARKER_MIME,
                "text/uri-list",
                "text/plain;charset=utf-8",
                "UTF8_STRING",
                "text/plain",
            ],
        }
    }

    fn bytes_for_mime(&self, mime: &str) -> Option<Vec<u8>> {
        let low = mime.to_ascii_lowercase();
        if low == SELF_MARKER_MIME {
            return Some(b"1".to_vec());
        }
        match self {
            WaylandWriteData::Text(t) => Some(t.as_bytes().to_vec()),
            WaylandWriteData::ImagePng(png) if low.contains("png") => Some(png.clone()),
            WaylandWriteData::Files(paths) if low == "text/uri-list" => {
                Some(encode_uri_list(paths).into_bytes())
            }
            WaylandWriteData::Files(paths) => Some(paths.join("\n").into_bytes()),
            _ => None,
        }
    }

    fn to_payload(&self) -> ClipboardPayload {
        match self {
            WaylandWriteData::Text(t) => ClipboardPayload::Text(t.clone()),
            WaylandWriteData::ImagePng(png) => {
                let (w, h) = crate::core::clipboard_manager::parse_png_dimensions(png);
                ClipboardPayload::Image {
                    png_bytes: png.clone(),
                    width: w,
                    height: h,
                }
            }
            WaylandWriteData::Files(p) => ClipboardPayload::Files(p.clone()),
        }
    }
}

enum WlCmd {
    Write(WaylandWriteData, std::sync::mpsc::Sender<bool>),
    SyncNow(std::sync::mpsc::Sender<Option<ClipboardPayload>>),
    Stop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveProtocol {
    ExtDataControl,
    WlrDataControl,
}

struct NativeWaylandState {
    seat: Option<wl_seat::WlSeat>,
    ext_manager: Option<ExtDataControlManagerV1>,
    wlr_manager: Option<ZwlrDataControlManagerV1>,
    ext_device: Option<ExtDataControlDeviceV1>,
    wlr_device: Option<ZwlrDataControlDeviceV1>,
    ext_offers: HashMap<wayland_client::backend::ObjectId, Vec<String>>,
    wlr_offers: HashMap<wayland_client::backend::ObjectId, Vec<String>>,
    ext_current_offer: Option<(ExtDataControlOfferV1, Vec<String>)>,
    wlr_current_offer: Option<(ZwlrDataControlOfferV1, Vec<String>)>,
    // Track our own outgoing selection sources so we serve `Send` requests in background
    ext_source: Option<ExtDataControlSourceV1>,
    wlr_source: Option<ZwlrDataControlSourceV1>,
    owned_data: Option<WaylandWriteData>,
    // Pending selection offer to read after dispatch completes
    pending_read: Option<PendingOfferRead>,
}

enum PendingOfferRead {
    Ext(ExtDataControlOfferV1, Vec<String>),
    Wlr(ZwlrDataControlOfferV1, Vec<String>),
}

impl NativeWaylandState {
    fn new() -> Self {
        Self {
            seat: None,
            ext_manager: None,
            wlr_manager: None,
            ext_device: None,
            wlr_device: None,
            ext_offers: HashMap::new(),
            wlr_offers: HashMap::new(),
            ext_current_offer: None,
            wlr_current_offer: None,
            ext_source: None,
            wlr_source: None,
            owned_data: None,
            pending_read: None,
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for NativeWaylandState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind::<wl_seat::WlSeat, _, _>(name, 1, qh, ()));
                }
                "ext_data_control_manager_v1" if state.ext_manager.is_none() => {
                    state.ext_manager = Some(registry.bind::<ExtDataControlManagerV1, _, _>(
                        name,
                        version.min(1),
                        qh,
                        (),
                    ));
                }
                "zwlr_data_control_manager_v1" if state.wlr_manager.is_none() => {
                    state.wlr_manager = Some(registry.bind::<ZwlrDataControlManagerV1, _, _>(
                        name,
                        version.min(2),
                        qh,
                        (),
                    ));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for NativeWaylandState {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for NativeWaylandState {
    fn event(
        _: &mut Self,
        _: &ExtDataControlManagerV1,
        _: <ExtDataControlManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlManagerV1, ()> for NativeWaylandState {
    fn event(
        _: &mut Self,
        _: &ZwlrDataControlManagerV1,
        _: <ZwlrDataControlManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for NativeWaylandState {
    fn event(
        state: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::DataOffer { id } => {
                state.ext_offers.insert(id.id(), Vec::new());
            }
            ext_data_control_device_v1::Event::Selection { id } => {
                if let Some((old, _)) = state.ext_current_offer.take() {
                    old.destroy();
                }
                if let Some(offer) = id {
                    let mimes = state.ext_offers.remove(&offer.id()).unwrap_or_default();
                    let is_self = mimes.iter().any(|m| m.eq_ignore_ascii_case(SELF_MARKER_MIME));
                    let is_secret = has_password_manager_mime(&mimes);
                    state.ext_current_offer = Some((offer.clone(), mimes.clone()));
                    if !is_self {
                        // Another app took over clipboard (even if compositor fires Selection before Cancelled)
                        state.owned_data = None;
                        if !is_secret {
                            state.pending_read = Some(PendingOfferRead::Ext(offer, mimes));
                        }
                    }
                }
            }
            ext_data_control_device_v1::Event::PrimarySelection { id } => {
                if let Some(offer) = id {
                    state.ext_offers.remove(&offer.id());
                    offer.destroy();
                }
            }
            ext_data_control_device_v1::Event::Finished => {
                state.ext_device = None;
                state.ext_source = None;
                state.owned_data = None;
                state.ext_offers.clear();
            }
            _ => {}
        }
    }

    event_created_child!(NativeWaylandState, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ExtDataControlOfferV1, ()> for NativeWaylandState {
    fn event(
        state: &mut Self,
        offer: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.ext_offers.entry(offer.id()).or_default().push(mime_type);
        }
    }
}

impl Dispatch<ExtDataControlSourceV1, ()> for NativeWaylandState {
    fn event(
        state: &mut Self,
        source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                if let Some(ref data) = state.owned_data
                    && let Some(bytes) = data.bytes_for_mime(&mime_type)
                {
                    spawn_fd_writer(fd, bytes);
                }
            }
            ext_data_control_source_v1::Event::Cancelled => {
                if state
                    .ext_source
                    .as_ref()
                    .is_some_and(|s| s.id() == source.id())
                {
                    state.ext_source = None;
                    state.owned_data = None;
                }
                source.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for NativeWaylandState {
    fn event(
        state: &mut Self,
        _: &ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_device_v1::Event::DataOffer { id } => {
                state.wlr_offers.insert(id.id(), Vec::new());
            }
            zwlr_data_control_device_v1::Event::Selection { id } => {
                if let Some((old, _)) = state.wlr_current_offer.take() {
                    old.destroy();
                }
                if let Some(offer) = id {
                    let mimes = state.wlr_offers.remove(&offer.id()).unwrap_or_default();
                    let is_self = mimes.iter().any(|m| m.eq_ignore_ascii_case(SELF_MARKER_MIME));
                    let is_secret = has_password_manager_mime(&mimes);
                    state.wlr_current_offer = Some((offer.clone(), mimes.clone()));
                    if !is_self {
                        // Another app took over clipboard (even if compositor fires Selection before Cancelled)
                        state.owned_data = None;
                        if !is_secret {
                            state.pending_read = Some(PendingOfferRead::Wlr(offer, mimes));
                        }
                    }
                }
            }
            zwlr_data_control_device_v1::Event::PrimarySelection { id } => {
                if let Some(offer) = id {
                    state.wlr_offers.remove(&offer.id());
                    offer.destroy();
                }
            }
            zwlr_data_control_device_v1::Event::Finished => {
                state.wlr_device = None;
                state.wlr_source = None;
                state.owned_data = None;
                state.wlr_offers.clear();
            }
            _ => {}
        }
    }

    event_created_child!(NativeWaylandState, ZwlrDataControlDeviceV1, [
        zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ZwlrDataControlOfferV1, ()> for NativeWaylandState {
    fn event(
        state: &mut Self,
        offer: &ZwlrDataControlOfferV1,
        event: zwlr_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.wlr_offers.entry(offer.id()).or_default().push(mime_type);
        }
    }
}

impl Dispatch<ZwlrDataControlSourceV1, ()> for NativeWaylandState {
    fn event(
        state: &mut Self,
        source: &ZwlrDataControlSourceV1,
        event: zwlr_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_source_v1::Event::Send { mime_type, fd } => {
                if let Some(ref data) = state.owned_data
                    && let Some(bytes) = data.bytes_for_mime(&mime_type)
                {
                    spawn_fd_writer(fd, bytes);
                }
            }
            zwlr_data_control_source_v1::Event::Cancelled => {
                if state
                    .wlr_source
                    .as_ref()
                    .is_some_and(|s| s.id() == source.id())
                {
                    state.wlr_source = None;
                    state.owned_data = None;
                }
                source.destroy();
            }
            _ => {}
        }
    }
}

fn spawn_fd_writer(fd: OwnedFd, bytes: Vec<u8>) {
    // Cap concurrent background paste writers so rapid paste bursts cannot exhaust threads
    if ACTIVE_WL_WRITERS.load(Ordering::Relaxed) >= 8 {
        drop(fd);
        return;
    }
    ACTIVE_WL_WRITERS.fetch_add(1, Ordering::AcqRel);
    let _ = std::thread::Builder::new()
        .name("wayland-fd-write".into())
        .spawn(move || {
            let mut f = std::fs::File::from(fd);
            let _ = f.write_all(&bytes);
            let _ = f.flush();
            ACTIVE_WL_WRITERS.fetch_sub(1, Ordering::AcqRel);
        });
}

fn create_os_pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    unsafe {
        libc::fcntl(fds[0], libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(fds[1], libc::F_SETFD, libc::FD_CLOEXEC);
        Some((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])))
    }
}

/// Read up to 32MB from a Wayland data offer pipe with a 2.5s timeout so hung clients never freeze us.
fn read_pipe_with_timeout(read_fd: OwnedFd, timeout_ms: i32) -> Option<Vec<u8>> {
    let raw = read_fd.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(raw, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
    let mut file = std::fs::File::from(read_fd);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16384];
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms as u64);

    loop {
        let rem = deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_millis() as i32;
        if rem <= 0 {
            break;
        }
        let mut pfd = libc::pollfd {
            fd: raw,
            events: libc::POLLIN,
            revents: 0,
        };
        let pr = unsafe { libc::poll(&mut pfd, 1, rem.min(200)) };
        if pr < 0 {
            break;
        }
        if pr == 0 {
            continue;
        }
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > 32 * 1024 * 1024 {
                    return None;
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(_) => break,
        }
    }
    if buf.is_empty() { None } else { Some(buf) }
}

fn decode_offer_pipe(kind: &'static str, rfd: OwnedFd, timeout_ms: i32) -> Option<ClipboardPayload> {
    let raw = read_pipe_with_timeout(rfd, timeout_ms)?;
    match kind {
        "file" => {
            let paths = parse_uri_list(&raw);
            if paths.is_empty() {
                None
            } else {
                Some(ClipboardPayload::Files(paths))
            }
        }
        "image" => {
            let (png_bytes, width, height) = normalize_image_to_png(&raw)?;
            Some(ClipboardPayload::Image {
                png_bytes,
                width,
                height,
            })
        }
        "text" => {
            let text = String::from_utf8_lossy(&raw).into_owned();
            if text.trim().is_empty() {
                None
            } else {
                Some(ClipboardPayload::Text(text))
            }
        }
        "html" => {
            let plain = strip_html_to_plain(&String::from_utf8_lossy(&raw));
            if plain.is_empty() {
                None
            } else {
                Some(ClipboardPayload::Text(plain))
            }
        }
        _ => None,
    }
}

/// Spawn an independent worker thread that tries candidate MIMEs in priority order with automatic
/// fallback (so an empty/timed-out image target from WPS/Firefox cleanly falls back to plain text).
fn spawn_offer_reader_thread(
    conn: Connection,
    offer: PendingOfferRead,
    shared_dedup: SharedClipDedup,
    event_tx: mpsc::UnboundedSender<PlatformEvent>,
    emit_event: bool,
    sync_reply: Option<std::sync::mpsc::Sender<Option<ClipboardPayload>>>,
) {
    let mimes = match &offer {
        PendingOfferRead::Ext(_, m) | PendingOfferRead::Wlr(_, m) => m,
    };
    if mimes.iter().any(|m| m.eq_ignore_ascii_case(SELF_MARKER_MIME))
        || has_password_manager_mime(mimes)
    {
        if let Some(reply) = sync_reply {
            let _ = reply.send(None);
        }
        return;
    }
    let candidates = prioritize_clipboard_mimes(mimes);
    if candidates.is_empty() {
        logger::log_info(format!(
            "Clipboard[wayland] offer skipped (no supported MIME in {:?})",
            mimes
        ));
        if let Some(reply) = sync_reply {
            let _ = reply.send(None);
        }
        return;
    }

    if ACTIVE_WL_READERS.load(Ordering::Relaxed) >= 4 {
        if let Some(reply) = sync_reply {
            let _ = reply.send(None);
        }
        return;
    }
    ACTIVE_WL_READERS.fetch_add(1, Ordering::AcqRel);
    let _ = std::thread::Builder::new()
        .name("wayland-offer-read".into())
        .spawn(move || {
            let mut payload: Option<ClipboardPayload> = None;
            let mut chosen_mime = String::new();
            for (kind, mime) in &candidates {
                let Some((rfd, wfd)) = create_os_pipe() else {
                    break;
                };
                match &offer {
                    PendingOfferRead::Ext(o, _) => o.receive(mime.clone(), wfd.as_fd()),
                    PendingOfferRead::Wlr(o, _) => o.receive(mime.clone(), wfd.as_fd()),
                }
                let _ = conn.flush();
                // Crucial: drop our write end immediately so EOF is delivered once source finishes writing!
                drop(wfd);

                let timeout = if *kind == "image" { 2200 } else { 1500 };
                if let Some(p) = decode_offer_pipe(kind, rfd, timeout) {
                    chosen_mime = mime.clone();
                    payload = Some(p);
                    break;
                }
            }

            if let Some(ref p) = payload {
                let fp = p.content_hash();
                let is_new = shared_dedup.accept_if_new(&fp);
                if emit_event && (is_new || sync_reply.is_some()) {
                    logger::log_info(format!(
                        "Clipboard[wayland] captured mime={chosen_mime}"
                    ));
                    let _ = event_tx.send(PlatformEvent::ClipboardCaptured(p.clone()));
                }
            } else {
                let tried: Vec<&str> = candidates.iter().map(|(_, m)| m.as_str()).collect();
                logger::log_warn(format!(
                    "Clipboard[wayland] all candidate MIMEs returned empty/timeout: {:?}",
                    tried
                ));
            }

            if let Some(reply) = sync_reply {
                let _ = reply.send(payload);
            }
            ACTIVE_WL_READERS.fetch_sub(1, Ordering::AcqRel);
        });
}

struct NativeWaylandService {
    cmd_tx: std::sync::mpsc::Sender<WlCmd>,
    wake_wfd: Mutex<Option<OwnedFd>>,
    protocol: ActiveProtocol,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl NativeWaylandService {
    fn try_start(
        event_tx: mpsc::UnboundedSender<PlatformEvent>,
        shared_dedup: SharedClipDedup,
    ) -> Option<Self> {
        let conn = Connection::connect_to_env().ok()?;
        let mut queue = conn.new_event_queue::<NativeWaylandState>();
        let qh = queue.handle();
        let display = conn.display();
        let _registry = display.get_registry(&qh, ());

        let mut state = NativeWaylandState::new();
        queue.roundtrip(&mut state).ok()?;

        let seat = state.seat.clone()?;
        let protocol = if let Some(ref mgr) = state.ext_manager {
            state.ext_device = Some(mgr.get_data_device(&seat, &qh, ()));
            ActiveProtocol::ExtDataControl
        } else if let Some(ref mgr) = state.wlr_manager {
            state.wlr_device = Some(mgr.get_data_device(&seat, &qh, ()));
            ActiveProtocol::WlrDataControl
        } else {
            return None;
        };

        // Second roundtrip to verify compositor didn't immediately send `finished`
        queue.roundtrip(&mut state).ok()?;
        let alive = match protocol {
            ActiveProtocol::ExtDataControl => state.ext_device.is_some(),
            ActiveProtocol::WlrDataControl => state.wlr_device.is_some(),
        };
        if !alive {
            return None;
        }

        let (wake_rfd, wake_wfd) = create_os_pipe()?;
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<WlCmd>();
        let paused = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));

        let paused_cl = paused.clone();
        let stop_cl = stop.clone();

        std::thread::Builder::new()
            .name("wayland-data-control".into())
            .spawn(move || {
                run_native_wayland_loop(
                    conn,
                    queue,
                    qh,
                    state,
                    protocol,
                    wake_rfd,
                    cmd_rx,
                    event_tx,
                    shared_dedup,
                    paused_cl,
                    stop_cl,
                );
            })
            .ok()?;

        Some(Self {
            cmd_tx,
            wake_wfd: Mutex::new(Some(wake_wfd)),
            protocol,
            paused,
            stop,
        })
    }

    fn wake(&self) {
        if let Some(ref fd) = *self.wake_wfd.lock().unwrap() {
            let b = [1u8];
            unsafe {
                libc::write(fd.as_raw_fd(), b.as_ptr() as *const _, 1);
            }
        }
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    fn write(&self, data: WaylandWriteData) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.cmd_tx.send(WlCmd::Write(data, tx)).is_err() {
            return false;
        }
        self.wake();
        rx.recv_timeout(Duration::from_millis(1200)).unwrap_or(false)
    }

    fn sync_now(&self) -> Option<ClipboardPayload> {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.cmd_tx.send(WlCmd::SyncNow(tx)).is_err() {
            return None;
        }
        self.wake();
        rx.recv_timeout(Duration::from_millis(2500)).ok().flatten()
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.cmd_tx.send(WlCmd::Stop);
        self.wake();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_native_wayland_loop(
    conn: Connection,
    mut queue: wayland_client::EventQueue<NativeWaylandState>,
    qh: QueueHandle<NativeWaylandState>,
    mut state: NativeWaylandState,
    protocol: ActiveProtocol,
    wake_rfd: OwnedFd,
    cmd_rx: std::sync::mpsc::Receiver<WlCmd>,
    event_tx: mpsc::UnboundedSender<PlatformEvent>,
    shared_dedup: SharedClipDedup,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    // Seed fingerprint from initial selection on a worker thread without emitting into history
    if let Some(init_offer) = state.pending_read.take() {
        spawn_offer_reader_thread(
            conn.clone(),
            init_offer,
            shared_dedup.clone(),
            event_tx.clone(),
            false,
            None,
        );
    }

    let wake_raw = wake_rfd.as_raw_fd();
    unsafe {
        let fl = libc::fcntl(wake_raw, libc::F_GETFL);
        if fl >= 0 {
            libc::fcntl(wake_raw, libc::F_SETFL, fl | libc::O_NONBLOCK);
        }
    }

    while !stop.load(Ordering::Relaxed) {
        // 1. Handle commands from UI
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                WlCmd::Stop => return,
                WlCmd::Write(data, reply) => {
                    shared_dedup.mark_seen(&data.to_payload().content_hash());
                    let ok = apply_wayland_selection(&conn, &qh, &mut state, protocol, data);
                    let _ = reply.send(ok);
                }
                WlCmd::SyncNow(reply) => {
                    if let Some(ref own) = state.owned_data {
                        let p = own.to_payload();
                        shared_dedup.mark_seen(&p.content_hash());
                        let _ = event_tx.send(PlatformEvent::ClipboardCaptured(p.clone()));
                        let _ = reply.send(Some(p));
                    } else {
                        let cur = match protocol {
                            ActiveProtocol::ExtDataControl => state
                                .ext_current_offer
                                .as_ref()
                                .map(|(o, m)| PendingOfferRead::Ext(o.clone(), m.clone())),
                            ActiveProtocol::WlrDataControl => state
                                .wlr_current_offer
                                .as_ref()
                                .map(|(o, m)| PendingOfferRead::Wlr(o.clone(), m.clone())),
                        };
                        if let Some(offer) = cur {
                            spawn_offer_reader_thread(
                                conn.clone(),
                                offer,
                                shared_dedup.clone(),
                                event_tx.clone(),
                                true,
                                Some(reply),
                            );
                        } else {
                            let _ = reply.send(None);
                        }
                    }
                }
            }
        }

        // 2. Dispatch pending Wayland events & offload pipe reads to independent worker threads
        if queue.dispatch_pending(&mut state).is_err() {
            break;
        }
        if let Some(offer) = state.pending_read.take()
            && !paused.load(Ordering::Relaxed)
        {
            spawn_offer_reader_thread(
                conn.clone(),
                offer,
                shared_dedup.clone(),
                event_tx.clone(),
                true,
                None,
            );
        }

        let _ = conn.flush();

        // 3. Poll Wayland connection fd + wakeup pipe fd (zero CPU when idle!)
        if let Some(guard) = queue.prepare_read() {
            let wl_fd = guard.connection_fd().as_raw_fd();
            let mut pfds = [
                libc::pollfd {
                    fd: wl_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: wake_raw,
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let pr = unsafe { libc::poll(pfds.as_mut_ptr(), 2, 500) };
            if pr > 0 && (pfds[0].revents & libc::POLLIN) != 0 {
                if guard.read().is_err() {
                    break;
                }
            } else {
                drop(guard);
            }
            if pr > 0 && (pfds[1].revents & libc::POLLIN) != 0 {
                let mut drain = [0u8; 64];
                unsafe {
                    while libc::read(wake_raw, drain.as_mut_ptr() as *mut _, drain.len()) > 0 {}
                }
            }
        }
    }

    if !stop.load(Ordering::Relaxed) {
        let _ = event_tx.send(PlatformEvent::ClipboardStatusChanged {
            is_bg_active: false,
            message: "Wayland 剪贴板监听连接已中断，已切换为“窗口激活时同步”模式".into(),
        });
    }
}

fn apply_wayland_selection(
    conn: &Connection,
    qh: &QueueHandle<NativeWaylandState>,
    state: &mut NativeWaylandState,
    protocol: ActiveProtocol,
    data: WaylandWriteData,
) -> bool {
    let mimes = data.offered_mimes();
    state.owned_data = Some(data);
    match protocol {
        ActiveProtocol::ExtDataControl => {
            let (Some(mgr), Some(dev)) = (&state.ext_manager, &state.ext_device) else {
                return false;
            };
            let src = mgr.create_data_source(qh, ());
            for m in mimes {
                src.offer(m.to_string());
            }
            dev.set_selection(Some(&src));
            if let Some(old) = state.ext_source.replace(src) {
                old.destroy();
            }
            conn.flush().is_ok()
        }
        ActiveProtocol::WlrDataControl => {
            let (Some(mgr), Some(dev)) = (&state.wlr_manager, &state.wlr_device) else {
                return false;
            };
            let src = mgr.create_data_source(qh, ());
            for m in mimes {
                src.offer(m.to_string());
            }
            dev.set_selection(Some(&src));
            if let Some(old) = state.wlr_source.replace(src) {
                old.destroy();
            }
            conn.flush().is_ok()
        }
    }
}

// =========================================================================
// Tier 3 Fallback: external `wl-paste` / `wl-copy` if present
// =========================================================================
fn find_bin(name: &str) -> Option<PathBuf> {
    let app_root = get_app_root();
    for cand in [
        app_root.join("bin").join(name),
        app_root.parent().map(|p| p.join("bin").join(name)).unwrap_or_default(),
    ] {
        if cand.is_file() {
            return Some(cand);
        }
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn read_via_wl_paste(wl_paste: &Path) -> Option<ClipboardPayload> {
    let types_out = Command::new(wl_paste).arg("--list-types").output().ok()?;
    if !types_out.status.success() {
        return None;
    }
    let mimes: Vec<String> = String::from_utf8_lossy(&types_out.stdout)
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if mimes.iter().any(|m| m.eq_ignore_ascii_case(SELF_MARKER_MIME)) {
        return None;
    }
    for (kind, mime) in prioritize_clipboard_mimes(&mimes) {
        let mut cmd = Command::new(wl_paste);
        if kind == "text" {
            cmd.arg("--no-newline");
        }
        let Ok(out) = cmd.arg("--type").arg(&mime).output() else {
            continue;
        };
        if !out.status.success() || out.stdout.is_empty() {
            continue;
        }
        let parsed = match kind {
            "file" => {
                let paths = parse_uri_list(&out.stdout);
                if paths.is_empty() {
                    None
                } else {
                    Some(ClipboardPayload::Files(paths))
                }
            }
            "image" => normalize_image_to_png(&out.stdout).map(|(png_bytes, width, height)| {
                ClipboardPayload::Image {
                    png_bytes,
                    width,
                    height,
                }
            }),
            "text" => {
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                if text.trim().is_empty() {
                    None
                } else {
                    Some(ClipboardPayload::Text(text))
                }
            }
            "html" => {
                let plain = strip_html_to_plain(&String::from_utf8_lossy(&out.stdout));
                if plain.is_empty() {
                    None
                } else {
                    Some(ClipboardPayload::Text(plain))
                }
            }
            _ => None,
        };
        if parsed.is_some() {
            return parsed;
        }
    }
    None
}

fn write_via_wl_copy(wl_copy: &Path, data: &WaylandWriteData) -> bool {
    let (mime, bytes) = match data {
        WaylandWriteData::Text(t) => ("text/plain;charset=utf-8", t.as_bytes().to_vec()),
        WaylandWriteData::ImagePng(b) => ("image/png", b.clone()),
        WaylandWriteData::Files(p) => ("text/uri-list", encode_uri_list(p).into_bytes()),
    };
    let Ok(mut child) = Command::new(wl_copy)
        .arg("--type")
        .arg(mime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&bytes);
    }
    true
}

// =========================================================================
// Unified Wayland Backend (Tier 1 -> Tier 2 -> Tier 3 -> Tier 4 -> Tier 5)
// =========================================================================
enum WaylandClipMode {
    Native(NativeWaylandService),
    WlPaste {
        bin: PathBuf,
        child: Mutex<Option<Child>>,
        stop: Arc<AtomicBool>,
        paused: Arc<AtomicBool>,
    },
    XWaylandBridge(X11ClipboardService),
    Degraded,
}

pub struct LinuxWaylandBackend {
    tx: mpsc::UnboundedSender<PlatformEvent>,
    started: AtomicBool,
    mode: Mutex<WaylandClipMode>,
    /// Parallel XWayland XFixes co-listener so XWayland apps (WPS, Firefox) are captured even
    /// when the Wayland compositor doesn't bridge XWayland selections to `data-control`.
    xwayland_co: Mutex<Option<X11ClipboardService>>,
    shared_dedup: SharedClipDedup,
    bg_active: AtomicBool,
    mode_note: Mutex<String>,
    tray: Mutex<Option<LinuxTrayHandle>>,
    has_portal_shortcuts: AtomicBool,
}

impl LinuxWaylandBackend {
    pub fn new(tx: mpsc::UnboundedSender<PlatformEvent>) -> Self {
        Self {
            tx,
            started: AtomicBool::new(false),
            mode: Mutex::new(WaylandClipMode::Degraded),
            xwayland_co: Mutex::new(None),
            shared_dedup: SharedClipDedup::new(),
            bg_active: AtomicBool::new(false),
            mode_note: Mutex::new(
                "正在初始化 Wayland 后台剪贴板监听（ext-data-control / wlr-data-control）...".into(),
            ),
            tray: Mutex::new(None),
            has_portal_shortcuts: AtomicBool::new(false),
        }
    }

    fn try_attach_xwayland_co_listener(&self) -> bool {
        if std::env::var("DISPLAY").is_ok_and(|d| !d.trim().is_empty())
            && let Some(svc) =
                X11ClipboardService::start_co_listener(self.tx.clone(), self.shared_dedup.clone())
        {
            *self.xwayland_co.lock().unwrap() = Some(svc);
            return true;
        }
        false
    }
}

impl PlatformBackend for LinuxWaylandBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        let bg = self.bg_active.load(Ordering::Relaxed);
        let note = self.mode_note.lock().unwrap().clone();
        let has_portal = self.has_portal_shortcuts.load(Ordering::Relaxed);
        PlatformCapabilities {
            platform_name: "linux-wayland".into(),
            display_label: "Linux (Wayland)".into(),
            session_type: "wayland".into(),
            supports_background_clipboard: bg,
            clipboard_mode_note: note,
            supports_global_hotkey: false,
            hotkey_mode_note: if has_portal {
                "Wayland 限制应用直接抢占热键，请绑定 --toggle 到系统快捷键（已检测到 GlobalShortcuts Portal）".into()
            } else {
                "Wayland 限制应用直接抢占全局热键，请复制 --toggle 命令绑定到系统快捷键".into()
            },
            supports_edge_docking: false,
            edge_docking_note:
                "Wayland 禁止应用读取全局窗口坐标与主动贴边移动，已自动切换为「系统托盘 + 快捷键呼出」模式"
                    .into(),
            supports_auto_paste: false,
            auto_paste_note:
                "Wayland 禁止跨窗口注入按键，点击条目将写入剪贴板并隐藏主窗，请手动 Ctrl+V 粘贴"
                    .into(),
            supports_screen_capture: find_bin("grim").is_some(),
            screen_capture_note:
                "Wayland 严禁 grabWindow(0)，V2.0 截图将通过 org.freedesktop.portal.Screenshot 或 grim 完成"
                    .into(),
            has_compositor: true, // Wayland always composites surfaces
        }
    }

    fn start(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        *self.tray.lock().unwrap() = Some(LinuxTrayHandle::spawn(self.tx.clone()));
        self.has_portal_shortcuts
            .store(probe_portal_global_shortcuts(), Ordering::Relaxed);

        // Tier 1 & Tier 2: Pure-Rust native `ext-data-control-v1` / `zwlr-data-control-v1`
        if let Some(native) =
            NativeWaylandService::try_start(self.tx.clone(), self.shared_dedup.clone())
        {
            let has_xwl = self.try_attach_xwayland_co_listener();
            let proto = match native.protocol {
                ActiveProtocol::ExtDataControl => "ext-data-control",
                ActiveProtocol::WlrDataControl => "wlr-data-control",
            };
            let note = if has_xwl {
                format!("Wayland 后台剪贴板实时监听正常（原生 {proto} + XWayland 双通道）")
            } else {
                format!("Wayland 后台剪贴板实时监听正常（纯 Rust 原生 {proto} 协议）")
            };
            logger::log_info(format!(
                "Wayland clipboard started: protocol={proto} xwayland_co={has_xwl}"
            ));
            self.bg_active.store(true, Ordering::Relaxed);
            *self.mode_note.lock().unwrap() = note.clone();
            let _ = self.tx.send(PlatformEvent::ClipboardStatusChanged {
                is_bg_active: true,
                message: note,
            });
            *self.mode.lock().unwrap() = WaylandClipMode::Native(native);
            return;
        }

        // Tier 3: External `wl-paste --watch` fallback
        if let Some(wl_paste) = find_bin("wl-paste") {
            let stop = Arc::new(AtomicBool::new(false));
            let paused = Arc::new(AtomicBool::new(false));
            if let Ok(mut child) = Command::new(&wl_paste)
                .args(["--watch", "sh", "-c", "printf '__XC_WL_CHANGED__\\n'"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                std::thread::sleep(Duration::from_millis(220));
                if child.try_wait().ok().flatten().is_none() {
                    let stdout = child.stdout.take();
                    let tx_cl = self.tx.clone();
                    let bin_cl = wl_paste.clone();
                    let stop_cl = stop.clone();
                    let paused_cl = paused.clone();
                    let dedup_cl = self.shared_dedup.clone();
                    let _ = std::thread::Builder::new()
                        .name("wl-paste-watch".into())
                        .spawn(move || {
                            if let Some(out) = stdout {
                                for line in BufReader::new(out).lines().map_while(Result::ok) {
                                    if stop_cl.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    if line.contains("__XC_WL_CHANGED__")
                                        && !paused_cl.load(Ordering::Relaxed)
                                        && let Some(p) = read_via_wl_paste(&bin_cl)
                                    {
                                        let fp = p.content_hash();
                                        if dedup_cl.accept_if_new(&fp) {
                                            let _ = tx_cl.send(PlatformEvent::ClipboardCaptured(p));
                                        }
                                    }
                                }
                            }
                            if !stop_cl.load(Ordering::Relaxed) {
                                let _ = tx_cl.send(PlatformEvent::ClipboardStatusChanged {
                                    is_bg_active: false,
                                    message: "wl-paste 后台监听进程已退出，已切换为“窗口激活时同步”模式".into(),
                                });
                            }
                        });

                    let has_xwl = self.try_attach_xwayland_co_listener();
                    let note = if has_xwl {
                        "Wayland 后台剪贴板监听正常（wl-paste + XWayland 双通道）".to_string()
                    } else {
                        "Wayland 后台剪贴板监听正常（wl-paste data-control 协议）".to_string()
                    };
                    logger::log_info(format!(
                        "Wayland clipboard started: wl-paste xwayland_co={has_xwl}"
                    ));
                    self.bg_active.store(true, Ordering::Relaxed);
                    *self.mode_note.lock().unwrap() = note.clone();
                    let _ = self.tx.send(PlatformEvent::ClipboardStatusChanged {
                        is_bg_active: true,
                        message: note,
                    });
                    *self.mode.lock().unwrap() = WaylandClipMode::WlPaste {
                        bin: wl_paste,
                        child: Mutex::new(Some(child)),
                        stop,
                        paused,
                    };
                    return;
                }
            }
        }

        // Tier 4: XWayland `$DISPLAY` XFixes bridge fallback
        if std::env::var("DISPLAY").is_ok_and(|d| !d.trim().is_empty())
            && let Some(x11_bridge) =
                X11ClipboardService::start_co_listener(self.tx.clone(), self.shared_dedup.clone())
        {
            let note = "当前 Wayland 合成器未开放 data-control 协议，已启用 XWayland 桥接监听 + 窗口激活同步".to_string();
            logger::log_info("Wayland clipboard started: tier4 xwayland-only fallback");
            self.bg_active.store(true, Ordering::Relaxed);
            *self.mode_note.lock().unwrap() = note.clone();
            let _ = self.tx.send(PlatformEvent::ClipboardStatusChanged {
                is_bg_active: true,
                message: note,
            });
            *self.mode.lock().unwrap() = WaylandClipMode::XWaylandBridge(x11_bridge);
            return;
        }

        // Tier 5: Transparent degradation
        let msg = "当前 Wayland 合成器不支持后台剪贴板协议（ext-data-control / wlr-data-control），已自动切换为“窗口激活时同步”模式".to_string();
        logger::log_warn("Wayland clipboard degraded: no data-control and no XWayland");
        self.bg_active.store(false, Ordering::Relaxed);
        *self.mode_note.lock().unwrap() = msg.clone();
        let _ = self.tx.send(PlatformEvent::ClipboardStatusChanged {
            is_bg_active: false,
            message: msg,
        });
    }

    fn set_paused(&self, paused: bool) {
        match &*self.mode.lock().unwrap() {
            WaylandClipMode::Native(svc) => svc.set_paused(paused),
            WaylandClipMode::WlPaste { paused: p, .. } => p.store(paused, Ordering::Relaxed),
            WaylandClipMode::XWaylandBridge(svc) => svc.set_paused(paused),
            WaylandClipMode::Degraded => {}
        }
        if let Some(ref co) = *self.xwayland_co.lock().unwrap() {
            co.set_paused(paused);
        }
    }

    fn sync_clipboard_now(&self) -> Option<ClipboardPayload> {
        let primary = match &*self.mode.lock().unwrap() {
            WaylandClipMode::Native(svc) => svc.sync_now(),
            WaylandClipMode::WlPaste { bin, .. } => {
                read_via_wl_paste(bin).inspect(|p| {
                    self.shared_dedup.mark_seen(&p.content_hash());
                    let _ = self.tx.send(PlatformEvent::ClipboardCaptured(p.clone()));
                })
            }
            WaylandClipMode::XWaylandBridge(svc) => svc.sync_now(),
            WaylandClipMode::Degraded => find_bin("wl-paste")
                .and_then(|bin| read_via_wl_paste(&bin))
                .inspect(|p| {
                    self.shared_dedup.mark_seen(&p.content_hash());
                    let _ = self.tx.send(PlatformEvent::ClipboardCaptured(p.clone()));
                }),
        };
        if primary.is_some() {
            return primary;
        }
        if let Some(ref co) = *self.xwayland_co.lock().unwrap() {
            return co.sync_now();
        }
        None
    }

    fn write_clipboard_text(&self, text: &str) -> bool {
        let data = WaylandWriteData::Text(text.to_string());
        self.shared_dedup.mark_seen(&data.to_payload().content_hash());
        let primary_ok = match &*self.mode.lock().unwrap() {
            WaylandClipMode::Native(svc) => svc.write(data),
            WaylandClipMode::WlPaste { .. } => find_bin("wl-copy")
                .is_some_and(|wc| write_via_wl_copy(&wc, &data)),
            WaylandClipMode::XWaylandBridge(svc) => svc.write(X11WriteData::Text(text.to_string())),
            WaylandClipMode::Degraded => find_bin("wl-copy")
                .is_some_and(|wc| write_via_wl_copy(&wc, &data)),
        };
        let co_ok = if let Some(ref co) = *self.xwayland_co.lock().unwrap() {
            co.write(X11WriteData::Text(text.to_string()))
        } else {
            false
        };
        primary_ok || co_ok
    }

    fn write_clipboard_item(&self, item: &ClipboardItem, image_path: Option<&Path>) -> bool {
        let wl_data = match item.content_type.as_str() {
            "text" => WaylandWriteData::Text(item.text_content.clone()),
            "image" => {
                let Some(p) = image_path else { return false };
                let Ok(bytes) = std::fs::read(p) else {
                    return false;
                };
                WaylandWriteData::ImagePng(bytes)
            }
            "file" => {
                let paths: Vec<String> =
                    serde_json::from_str(&item.text_content).unwrap_or_default();
                if paths.is_empty() {
                    return false;
                }
                WaylandWriteData::Files(paths)
            }
            _ => return false,
        };
        self.shared_dedup
            .mark_seen(&wl_data.to_payload().content_hash());
        let xdata = match &wl_data {
            WaylandWriteData::Text(t) => X11WriteData::Text(t.clone()),
            WaylandWriteData::ImagePng(b) => X11WriteData::ImagePng(b.clone()),
            WaylandWriteData::Files(p) => X11WriteData::Files(p.clone()),
        };

        let primary_ok = match &*self.mode.lock().unwrap() {
            WaylandClipMode::Native(svc) => svc.write(wl_data),
            WaylandClipMode::WlPaste { .. } | WaylandClipMode::Degraded => {
                find_bin("wl-copy").is_some_and(|wc| write_via_wl_copy(&wc, &wl_data))
            }
            WaylandClipMode::XWaylandBridge(svc) => svc.write(xdata.clone()),
        };
        let co_ok = if let Some(ref co) = *self.xwayland_co.lock().unwrap() {
            co.write(xdata)
        } else {
            false
        };
        primary_ok || co_ok
    }

    fn register_hotkey(&self, _hotkey: &str) -> (bool, String) {
        (
            false,
            "Wayland 会话下请复制下方 --toggle 命令并在系统「设置 → 快捷键」中绑定呼出热键"
                .into(),
        )
    }

    fn unregister_hotkey(&self) {}
    fn remember_previous_foreground(&self) {}
    fn simulate_paste(&self) -> bool {
        false
    }

    fn send_notification(&self, title: &str, body: &str) {
        send_linux_notification(title, body);
    }

    fn play_alert_sound(&self) {
        play_linux_alert_sound();
    }

    fn set_tray_paused(&self, paused: bool) {
        if let Some(ref t) = *self.tray.lock().unwrap() {
            t.set_paused(paused);
        }
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        None
    }

    fn work_area(&self) -> (i32, i32, i32, i32) {
        (0, 0, 1280, 720)
    }

    fn set_window_skip_taskbar(&self, _raw_window_id: u64, _always_on_top: bool) {}

    fn cleanup(&self) {
        let mut mode = self.mode.lock().unwrap();
        let old = std::mem::replace(&mut *mode, WaylandClipMode::Degraded);
        match old {
            WaylandClipMode::Native(svc) => svc.stop(),
            WaylandClipMode::WlPaste { child, stop, .. } => {
                stop.store(true, Ordering::Relaxed);
                if let Some(mut c) = child.lock().unwrap().take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            WaylandClipMode::XWaylandBridge(svc) => svc.stop(),
            WaylandClipMode::Degraded => {}
        }
        if let Some(co) = self.xwayland_co.lock().unwrap().take() {
            co.stop();
        }
        if let Some(tray) = self.tray.lock().unwrap().take() {
            tray.shutdown();
        }
    }
}
