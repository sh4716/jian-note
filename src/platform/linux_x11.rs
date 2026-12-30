//! Pure-Rust Linux X11 platform adapter via `x11rb` (ZERO libX11.so / libxcb.so / libXtst.so deps!).
//! Compatible with UOS 1043/1060/1070 (Debian 10), Kylin V10 SP1 (Ubuntu 20.04), and all X11 desktops.

use crate::core::clipboard_manager::ClipboardPayload;
use crate::core::database::ClipboardItem;
use crate::core::logger;
use crate::core::text_tools::strip_html_to_plain;
use crate::platform::linux_tray::{LinuxTrayHandle, play_linux_alert_sound, send_linux_notification};
use crate::platform::{
    PlatformBackend, PlatformCapabilities, PlatformEvent, SharedClipDedup, encode_uri_list,
    normalize_image_to_png, parse_hotkey_string, parse_uri_list,
};
use std::collections::{HashMap, HashSet};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use x11rb::connection::Connection;
use x11rb::protocol::Event as XEvent;
use x11rb::protocol::randr;
use x11rb::protocol::shape;
use x11rb::protocol::xfixes::{self, SelectionEventMask};
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;
use x11rb::COPY_DEPTH_FROM_PARENT;

const INCR_THRESHOLD: usize = 256 * 1024;
const INCR_CHUNK: usize = 128 * 1024;

#[derive(Debug, Clone)]
pub enum X11WriteData {
    Text(String),
    ImagePng(Vec<u8>),
    Files(Vec<String>),
}

enum ClipCmd {
    Write(X11WriteData, std::sync::mpsc::Sender<bool>),
    SyncNow(std::sync::mpsc::Sender<Option<ClipboardPayload>>),
    Stop,
}

struct Atoms {
    clipboard: Atom,
    targets: Atom,
    utf8_string: Atom,
    string: Atom,
    text_atom: Atom,
    text_plain_utf8: Atom,
    text_plain_utf8_upper: Atom,
    text_plain_utf8_sp: Atom,
    text_plain_utf8_sp_upper: Atom,
    text_plain: Atom,
    text_html: Atom,
    text_html_utf8: Atom,
    text_rtf: Atom,
    app_rtf: Atom,
    text_uri_list: Atom,
    image_png: Atom,
    image_bmp: Atom,
    image_jpeg: Atom,
    incr: Atom,
    prop: Atom,
    clipboard_manager: Atom,
    save_targets: Atom,
    password_hint: Atom,
    self_marker: Atom,
}

impl Atoms {
    fn intern(conn: &RustConnection) -> Option<Self> {
        let g = |name: &[u8]| -> Option<Atom> {
            conn.intern_atom(false, name).ok()?.reply().ok().map(|r| r.atom)
        };
        Some(Self {
            clipboard: g(b"CLIPBOARD")?,
            targets: g(b"TARGETS")?,
            utf8_string: g(b"UTF8_STRING")?,
            string: AtomEnum::STRING.into(),
            text_atom: g(b"TEXT")?,
            text_plain_utf8: g(b"text/plain;charset=utf-8")?,
            text_plain_utf8_upper: g(b"text/plain;charset=UTF-8")?,
            text_plain_utf8_sp: g(b"text/plain; charset=utf-8")?,
            text_plain_utf8_sp_upper: g(b"text/plain; charset=UTF-8")?,
            text_plain: g(b"text/plain")?,
            text_html: g(b"text/html")?,
            text_html_utf8: g(b"text/html;charset=utf-8")?,
            text_rtf: g(b"text/rtf")?,
            app_rtf: g(b"application/rtf")?,
            text_uri_list: g(b"text/uri-list")?,
            image_png: g(b"image/png")?,
            image_bmp: g(b"image/bmp")?,
            image_jpeg: g(b"image/jpeg")?,
            incr: g(b"INCR")?,
            prop: g(b"JIAN_NOTE_CLIP_PROP")?,
            clipboard_manager: g(b"CLIPBOARD_MANAGER")?,
            save_targets: g(b"SAVE_TARGETS")?,
            password_hint: g(b"x-kde-passwordManagerHint")?,
            self_marker: g(b"application/x-jian-note-internal")?,
        })
    }
}

struct IncrTransfer {
    requestor: Window,
    property: Atom,
    target: Atom,
    data: Vec<u8>,
    offset: usize,
    started_at: Instant,
}

/// Pure-Rust X11 clipboard service (event-driven via XFixes + fallback poll + persistent selection owner).
/// Also reused by `linux_wayland.rs` as an XWayland bridge fallback when Wayland data-control is absent.
pub struct X11ClipboardService {
    cmd_tx: std::sync::mpsc::Sender<ClipCmd>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl X11ClipboardService {
    pub fn start(
        event_tx: mpsc::UnboundedSender<PlatformEvent>,
        emit_active_status: bool,
    ) -> Option<Self> {
        Self::start_internal(
            event_tx,
            emit_active_status,
            None,
            None,
            SharedClipDedup::new(),
            "x11",
        )
    }

    /// Start an XWayland companion clipboard listener that shares deduplication with Wayland.
    pub fn start_co_listener(
        event_tx: mpsc::UnboundedSender<PlatformEvent>,
        shared_dedup: SharedClipDedup,
    ) -> Option<Self> {
        Self::start_internal(event_tx, false, None, None, shared_dedup, "xwayland")
    }

    pub fn start_with_focus_tracker(
        event_tx: mpsc::UnboundedSender<PlatformEvent>,
        emit_active_status: bool,
        prev_active_win: Option<Arc<AtomicU32>>,
        own_windows: Option<Arc<Mutex<HashSet<Window>>>>,
    ) -> Option<Self> {
        Self::start_internal(
            event_tx,
            emit_active_status,
            prev_active_win,
            own_windows,
            SharedClipDedup::new(),
            "x11",
        )
    }

    fn start_internal(
        event_tx: mpsc::UnboundedSender<PlatformEvent>,
        emit_active_status: bool,
        prev_active_win: Option<Arc<AtomicU32>>,
        own_windows: Option<Arc<Mutex<HashSet<Window>>>>,
        shared_dedup: SharedClipDedup,
        channel_tag: &'static str,
    ) -> Option<Self> {
        // Test initial X11 connect before claiming success
        let (conn, screen_num) = RustConnection::connect(None).ok()?;
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<ClipCmd>();
        let paused = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));

        let paused_cl = paused.clone();
        let stop_cl = stop.clone();

        std::thread::Builder::new()
            .name(format!("{channel_tag}-clipboard-svc"))
            .spawn(move || {
                run_x11_clipboard_loop(
                    conn,
                    screen_num,
                    event_tx,
                    cmd_rx,
                    paused_cl,
                    stop_cl,
                    emit_active_status,
                    prev_active_win,
                    own_windows,
                    shared_dedup,
                    channel_tag,
                );
            })
            .ok()?;

        Some(Self {
            cmd_tx,
            paused,
            stop,
        })
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn sync_now(&self) -> Option<ClipboardPayload> {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.cmd_tx.send(ClipCmd::SyncNow(tx)).is_err() {
            return None;
        }
        rx.recv_timeout(Duration::from_millis(1800)).ok().flatten()
    }

    pub fn write(&self, data: X11WriteData) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.cmd_tx.send(ClipCmd::Write(data, tx)).is_err() {
            return false;
        }
        rx.recv_timeout(Duration::from_millis(1200)).unwrap_or(false)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.cmd_tx.send(ClipCmd::Stop);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_x11_clipboard_loop(
    conn: RustConnection,
    screen_num: usize,
    event_tx: mpsc::UnboundedSender<PlatformEvent>,
    cmd_rx: std::sync::mpsc::Receiver<ClipCmd>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    emit_active_status: bool,
    prev_active_win: Option<Arc<AtomicU32>>,
    own_windows: Option<Arc<Mutex<HashSet<Window>>>>,
    shared_dedup: SharedClipDedup,
    channel_tag: &'static str,
) {
    let Some(atoms) = Atoms::intern(&conn) else {
        return;
    };
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let Ok(win) = conn.generate_id() else {
        return;
    };
    if conn
        .create_window(
            COPY_DEPTH_FROM_PARENT,
            win,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .is_err()
    {
        return;
    }

    // Subscribe to root _NET_ACTIVE_WINDOW PropertyNotify for 0ms external-window tracking
    // (critical on Kylin UKUI ukwm / UOS DDE so auto-paste works without hiding the main window!).
    let net_active_atom = if prev_active_win.is_some() {
        let _ = conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        );
        conn.intern_atom(false, b"_NET_ACTIVE_WINDOW")
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.atom)
    } else {
        None
    };
    let own_pid = std::process::id();
    if let (Some(slot), Some(active_atom)) = (&prev_active_win, net_active_atom)
        && let Some(cur) = read_root_active_window(&conn, root, active_atom)
        && is_external_x11_window(&conn, root, cur, own_pid, own_windows.as_ref())
    {
        slot.store(cur, Ordering::Relaxed);
    }

    // Enable XFixes clipboard change notifications
    let has_xfixes = xfixes::query_version(&conn, 5, 0)
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some();
    if has_xfixes {
        let _ = xfixes::select_selection_input(
            &conn,
            win,
            atoms.clipboard,
            SelectionEventMask::SET_SELECTION_OWNER,
        );
    }
    let _ = conn.flush();

    if emit_active_status {
        let _ = event_tx.send(PlatformEvent::ClipboardStatusChanged {
            is_bg_active: true,
            message: "Linux X11 后台剪贴板实时监听正常（纯 Rust XFixes + 轮询兜底）".into(),
        });
    }

    let mut owned_data: Option<X11WriteData> = None;
    let mut incr_transfers: HashMap<(Window, Atom), IncrTransfer> = HashMap::new();
    logger::log_info(format!(
        "Clipboard[{channel_tag}] listener ready (xfixes={has_xfixes})"
    ));
    if let Some(init) = read_x11_clipboard(&conn, win, &atoms) {
        shared_dedup.mark_seen(&init.content_hash());
    }

    let mut last_poll = Instant::now();
    let mut pending_check = false;

    let raw_fd = conn.stream().as_raw_fd();

    while !stop.load(Ordering::Relaxed) {
        // 1. Drain commands from app threads
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                ClipCmd::Stop => {
                    // Hand off owned selection to desktop CLIPBOARD_MANAGER via SAVE_TARGETS on clean exit
                    if owned_data.is_some() {
                        handover_to_clipboard_manager(
                            &conn,
                            win,
                            &atoms,
                            owned_data.as_ref(),
                            &mut incr_transfers,
                        );
                    }
                    return;
                }
                ClipCmd::Write(data, reply) => {
                    let fp = x11_write_to_payload(&data).content_hash();
                    shared_dedup.mark_seen(&fp);
                    owned_data = Some(data);
                    let ok = conn
                        .set_selection_owner(win, atoms.clipboard, x11rb::CURRENT_TIME)
                        .is_ok()
                        && conn.flush().is_ok();
                    let _ = reply.send(ok);
                }
                ClipCmd::SyncNow(reply) => {
                    let payload = if let Some(ref own) = owned_data {
                        Some(x11_write_to_payload(own))
                    } else {
                        read_x11_clipboard(&conn, win, &atoms)
                    };
                    if let Some(ref p) = payload {
                        shared_dedup.mark_seen(&p.content_hash());
                        let _ = event_tx.send(PlatformEvent::ClipboardCaptured(p.clone()));
                    }
                    let _ = reply.send(payload);
                }
            }
        }

        // 2. Poll X11 fd briefly (60ms) so commands & fallback poll stay responsive with ~0% CPU
        let mut pfd = libc::pollfd {
            fd: raw_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe {
            libc::poll(&mut pfd, 1, 60);
        }

        // 3. Process all queued X11 events
        while let Ok(Some(ev)) = conn.poll_for_event() {
            match ev {
                XEvent::XfixesSelectionNotify(sev) => {
                    if sev.selection == atoms.clipboard && sev.owner != win {
                        owned_data = None;
                        pending_check = true;
                    }
                }
                XEvent::SelectionClear(cev) => {
                    if cev.selection == atoms.clipboard {
                        owned_data = None;
                    }
                }
                XEvent::SelectionRequest(req) => {
                    handle_selection_request(
                        &conn,
                        &atoms,
                        req,
                        owned_data.as_ref(),
                        &mut incr_transfers,
                    );
                }
                XEvent::PropertyNotify(pev) => {
                    // 0ms event-driven tracking of external active window on X11 root
                    if pev.window == root
                        && Some(pev.atom) == net_active_atom
                        && let Some(ref slot) = prev_active_win
                        && let Some(cur) = read_root_active_window(&conn, root, pev.atom)
                        && is_external_x11_window(&conn, root, cur, own_pid, own_windows.as_ref())
                    {
                        slot.store(cur, Ordering::Relaxed);
                    }
                    if pev.state == Property::DELETE {
                        let key = (pev.window, pev.atom);
                        let done = if let Some(tr) = incr_transfers.get_mut(&key) {
                            let end = (tr.offset + INCR_CHUNK).min(tr.data.len());
                            let slice = &tr.data[tr.offset..end];
                            let _ = conn.change_property8(
                                PropMode::REPLACE,
                                tr.requestor,
                                tr.property,
                                tr.target,
                                slice,
                            );
                            let _ = conn.flush();
                            if slice.is_empty() {
                                true
                            } else {
                                tr.offset = end;
                                false
                            }
                        } else {
                            false
                        };
                        if done {
                            incr_transfers.remove(&key);
                        }
                    }
                }
                _ => {}
            }
        }

        // 4. Periodic fallback poll (800ms) for UKUI/DDE quirks + stale INCR timeout cleanup (15s)
        if last_poll.elapsed() >= Duration::from_millis(800) {
            last_poll = Instant::now();
            incr_transfers.retain(|_, tr| tr.started_at.elapsed() < Duration::from_secs(15));
            if owned_data.is_none() {
                pending_check = true;
            }
        }

        if pending_check {
            pending_check = false;
            if !paused.load(Ordering::Relaxed) && owned_data.is_none() {
                if let Some(payload) = read_x11_clipboard(&conn, win, &atoms) {
                    let fp = payload.content_hash();
                    if shared_dedup.accept_if_new(&fp) {
                        let kind = match &payload {
                            ClipboardPayload::Text(_) => "text",
                            ClipboardPayload::Image { .. } => "image",
                            ClipboardPayload::Files(_) => "files",
                        };
                        logger::log_info(format!("Clipboard[{channel_tag}] captured kind={kind}"));
                        let _ = event_tx.send(PlatformEvent::ClipboardCaptured(payload));
                    }
                }
            }
        }
    }
}

fn handover_to_clipboard_manager(
    conn: &RustConnection,
    win: Window,
    atoms: &Atoms,
    owned: Option<&X11WriteData>,
    incr_transfers: &mut HashMap<(Window, Atom), IncrTransfer>,
) {
    let mgr_owner = conn
        .get_selection_owner(atoms.clipboard_manager)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.owner)
        .unwrap_or(x11rb::NONE);
    if mgr_owner == x11rb::NONE {
        return;
    }
    let _ = conn.convert_selection(
        win,
        atoms.clipboard_manager,
        atoms.save_targets,
        x11rb::NONE,
        x11rb::CURRENT_TIME,
    );
    let _ = conn.flush();

    let deadline = Instant::now() + Duration::from_millis(400);
    let raw_fd = conn.stream().as_raw_fd();
    while Instant::now() < deadline {
        while let Ok(Some(ev)) = conn.poll_for_event() {
            match ev {
                XEvent::SelectionRequest(req) => {
                    handle_selection_request(conn, atoms, req, owned, incr_transfers);
                }
                XEvent::SelectionNotify(sn) if sn.selection == atoms.clipboard_manager => {
                    return;
                }
                _ => {}
            }
        }
        let mut pfd = libc::pollfd {
            fd: raw_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe {
            libc::poll(&mut pfd, 1, 20);
        }
    }
}

fn x11_write_to_payload(w: &X11WriteData) -> ClipboardPayload {
    match w {
        X11WriteData::Text(t) => ClipboardPayload::Text(t.clone()),
        X11WriteData::ImagePng(b) => {
            let (w, h) = crate::core::clipboard_manager::parse_png_dimensions(b);
            ClipboardPayload::Image {
                png_bytes: b.clone(),
                width: w,
                height: h,
            }
        }
        X11WriteData::Files(f) => ClipboardPayload::Files(f.clone()),
    }
}

fn handle_selection_request(
    conn: &RustConnection,
    atoms: &Atoms,
    req: SelectionRequestEvent,
    owned: Option<&X11WriteData>,
    incr_transfers: &mut HashMap<(Window, Atom), IncrTransfer>,
) {
    let property = if req.property == x11rb::NONE {
        req.target
    } else {
        req.property
    };
    let mut notify_prop = x11rb::NONE;

    if let Some(data) = owned {
        if req.target == atoms.targets {
            let offered: Vec<Atom> = match data {
                X11WriteData::Text(_) => vec![
                    atoms.targets,
                    atoms.self_marker,
                    atoms.utf8_string,
                    atoms.text_plain_utf8,
                    atoms.text_plain,
                    atoms.string,
                ],
                X11WriteData::ImagePng(_) => vec![atoms.targets, atoms.self_marker, atoms.image_png],
                X11WriteData::Files(_) => vec![
                    atoms.targets,
                    atoms.self_marker,
                    atoms.text_uri_list,
                    atoms.utf8_string,
                    atoms.text_plain_utf8,
                    atoms.string,
                ],
            };
            if conn
                .change_property32(
                    PropMode::REPLACE,
                    req.requestor,
                    property,
                    AtomEnum::ATOM,
                    &offered,
                )
                .is_ok()
            {
                notify_prop = property;
            }
        } else {
            let bytes_opt: Option<(Atom, Vec<u8>)> = if req.target == atoms.self_marker {
                Some((atoms.self_marker, b"1".to_vec()))
            } else {
                match data {
                    X11WriteData::Text(t)
                        if req.target == atoms.utf8_string
                            || req.target == atoms.text_plain_utf8
                            || req.target == atoms.text_plain_utf8_upper
                            || req.target == atoms.text_plain_utf8_sp
                            || req.target == atoms.text_plain_utf8_sp_upper
                            || req.target == atoms.text_plain
                            || req.target == atoms.text_atom
                            || req.target == atoms.string =>
                    {
                        Some((req.target, t.as_bytes().to_vec()))
                    }
                    X11WriteData::ImagePng(png) if req.target == atoms.image_png => {
                        Some((atoms.image_png, png.clone()))
                    }
                    X11WriteData::Files(paths) if req.target == atoms.text_uri_list => {
                        Some((atoms.text_uri_list, encode_uri_list(paths).into_bytes()))
                    }
                    X11WriteData::Files(paths)
                        if req.target == atoms.utf8_string
                            || req.target == atoms.text_plain_utf8
                            || req.target == atoms.text_plain_utf8_upper
                            || req.target == atoms.text_plain_utf8_sp
                            || req.target == atoms.text_plain_utf8_sp_upper
                            || req.target == atoms.text_plain
                            || req.target == atoms.text_atom
                            || req.target == atoms.string =>
                    {
                        Some((req.target, paths.join("\n").into_bytes()))
                    }
                    _ => None,
                }
            };

            if let Some((target_atom, bytes)) = bytes_opt {
                if bytes.len() > INCR_THRESHOLD {
                    let _ = conn.change_window_attributes(
                        req.requestor,
                        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
                    );
                    let total = bytes.len() as u32;
                    if conn
                        .change_property32(
                            PropMode::REPLACE,
                            req.requestor,
                            property,
                            atoms.incr,
                            &[total],
                        )
                        .is_ok()
                    {
                        incr_transfers.insert(
                            (req.requestor, property),
                            IncrTransfer {
                                requestor: req.requestor,
                                property,
                                target: target_atom,
                                data: bytes,
                                offset: 0,
                                started_at: Instant::now(),
                            },
                        );
                        notify_prop = property;
                    }
                } else if conn
                    .change_property8(
                        PropMode::REPLACE,
                        req.requestor,
                        property,
                        target_atom,
                        &bytes,
                    )
                    .is_ok()
                {
                    notify_prop = property;
                }
            }
        }
    }

    let notify = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: req.time,
        requestor: req.requestor,
        selection: req.selection,
        target: req.target,
        property: notify_prop,
    };
    let _ = conn.send_event(false, req.requestor, EventMask::NO_EVENT, notify);
    let _ = conn.flush();
}

fn request_selection_bytes(
    conn: &RustConnection,
    win: Window,
    atoms: &Atoms,
    target: Atom,
    timeout: Duration,
) -> Option<Vec<u8>> {
    let _ = conn.delete_property(win, atoms.prop);
    conn.convert_selection(win, atoms.clipboard, target, atoms.prop, x11rb::CURRENT_TIME)
        .ok()?;
    conn.flush().ok()?;

    let deadline = Instant::now() + timeout;
    let raw_fd = conn.stream().as_raw_fd();

    // Wait for SelectionNotify
    let mut got_notify = false;
    while Instant::now() < deadline {
        while let Ok(Some(ev)) = conn.poll_for_event() {
            if let XEvent::SelectionNotify(sn) = ev {
                if sn.selection == atoms.clipboard && sn.target == target {
                    if sn.property == x11rb::NONE {
                        return None;
                    }
                    got_notify = true;
                    break;
                }
            }
        }
        if got_notify {
            break;
        }
        let mut pfd = libc::pollfd {
            fd: raw_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe {
            libc::poll(&mut pfd, 1, 20);
        }
    }
    if !got_notify {
        return None;
    }

    let reply = conn
        .get_property(true, win, atoms.prop, AtomEnum::ANY, 0, u32::MAX / 4)
        .ok()?
        .reply()
        .ok()?;

    if reply.type_ != atoms.incr {
        return Some(reply.value);
    }

    // Handle INCR multi-chunk transfer for large clipboard items (e.g. big screenshots)
    let mut full = Vec::new();
    let incr_deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < incr_deadline {
        let mut got_new = false;
        while let Ok(Some(ev)) = conn.poll_for_event() {
            if let XEvent::PropertyNotify(pn) = ev
                && pn.window == win
                && pn.atom == atoms.prop
                && pn.state == Property::NEW_VALUE
            {
                got_new = true;
                break;
            }
        }
        if got_new {
            let chunk = conn
                .get_property(true, win, atoms.prop, AtomEnum::ANY, 0, u32::MAX / 4)
                .ok()?
                .reply()
                .ok()?;
            if chunk.value.is_empty() {
                return Some(full);
            }
            full.extend_from_slice(&chunk.value);
            if full.len() > 64 * 1024 * 1024 {
                return None;
            }
        } else {
            let mut pfd = libc::pollfd {
                fd: raw_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe {
                libc::poll(&mut pfd, 1, 20);
            }
        }
    }
    if full.is_empty() { None } else { Some(full) }
}

fn read_x11_clipboard(
    conn: &RustConnection,
    win: Window,
    atoms: &Atoms,
) -> Option<ClipboardPayload> {
    let owner = conn
        .get_selection_owner(atoms.clipboard)
        .ok()?
        .reply()
        .ok()?
        .owner;
    if owner == x11rb::NONE || owner == win {
        return None;
    }

    // Query TARGETS list (generous 1000ms timeout for ARM64 + dde-clipboard / WPS contention)
    let targets: Vec<Atom> = if let Some(raw) =
        request_selection_bytes(conn, win, atoms, atoms.targets, Duration::from_millis(1000))
    {
        raw.chunks_exact(4)
            .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    } else {
        vec![atoms.utf8_string, atoms.text_plain_utf8, atoms.text_plain, atoms.string]
    };

    // Skip our own mirrored selections and secret/password-manager selections
    if targets.contains(&atoms.self_marker) || targets.contains(&atoms.password_hint) {
        return None;
    }

    // 1. Files (`text/uri-list`)
    if targets.contains(&atoms.text_uri_list)
        && let Some(raw) = request_selection_bytes(
            conn,
            win,
            atoms,
            atoms.text_uri_list,
            Duration::from_millis(800),
        )
    {
        let paths = parse_uri_list(&raw);
        if !paths.is_empty() {
            return Some(ClipboardPayload::Files(paths));
        }
    }

    let text_atoms = [
        atoms.utf8_string,
        atoms.text_plain_utf8,
        atoms.text_plain_utf8_upper,
        atoms.text_plain_utf8_sp,
        atoms.text_plain_utf8_sp_upper,
        atoms.text_plain,
        atoms.text_atom,
        atoms.string,
    ];
    let html_atoms = [atoms.text_html_utf8, atoms.text_html];
    let img_atoms = [atoms.image_png, atoms.image_bmp, atoms.image_jpeg];

    let has_plain = text_atoms.iter().any(|a| targets.contains(a));
    let has_rich = html_atoms.iter().any(|a| targets.contains(a))
        || targets.contains(&atoms.text_rtf)
        || targets.contains(&atoms.app_rtf);

    let try_read_images = || -> Option<ClipboardPayload> {
        for img_atom in img_atoms {
            if targets.contains(&img_atom)
                && let Some(raw) =
                    request_selection_bytes(conn, win, atoms, img_atom, Duration::from_millis(2000))
                && let Some((png_bytes, width, height)) = normalize_image_to_png(&raw)
            {
                return Some(ClipboardPayload::Image {
                    png_bytes,
                    width,
                    height,
                });
            }
        }
        None
    };

    let try_read_text = || -> Option<ClipboardPayload> {
        for txt_atom in text_atoms {
            if targets.contains(&txt_atom)
                && let Some(raw) =
                    request_selection_bytes(conn, win, atoms, txt_atom, Duration::from_millis(900))
            {
                let text = String::from_utf8_lossy(&raw).into_owned();
                if !text.trim().is_empty() {
                    return Some(ClipboardPayload::Text(text));
                }
            }
        }
        None
    };

    let try_read_html = || -> Option<ClipboardPayload> {
        for html_atom in html_atoms {
            if targets.contains(&html_atom)
                && let Some(raw) =
                    request_selection_bytes(conn, win, atoms, html_atom, Duration::from_millis(900))
            {
                let plain = strip_html_to_plain(&String::from_utf8_lossy(&raw));
                if !plain.is_empty() {
                    return Some(ClipboardPayload::Text(plain));
                }
            }
        }
        None
    };

    // Smart rich-text priority: when WPS/Firefox offers both plain text and rich HTML/RTF
    // alongside optional preview images, read plain text first, then HTML, then images.
    if has_plain && has_rich {
        if let Some(p) = try_read_text() {
            return Some(p);
        }
        if let Some(p) = try_read_html() {
            return Some(p);
        }
        if let Some(p) = try_read_images() {
            return Some(p);
        }
    } else {
        if let Some(p) = try_read_images() {
            return Some(p);
        }
        if let Some(p) = try_read_text() {
            return Some(p);
        }
        if let Some(p) = try_read_html() {
            return Some(p);
        }
    }

    None
}

// =========================================================================
// Pure-Rust X11 Global Hotkey Manager (`x11rb` grab_key)
// =========================================================================
fn key_name_to_keysym(key: &str) -> Option<u32> {
    if key.len() == 1 {
        let ch = key.chars().next()?;
        if ch.is_ascii_alphabetic() {
            return Some(ch.to_ascii_lowercase() as u32);
        }
        if ch.is_ascii_digit() {
            return Some(ch as u32);
        }
        if ch == '`' || ch == '~' {
            return Some(0x0060);
        }
    }
    match key {
        "Space" => Some(0x0020),
        "Tab" => Some(0xff09),
        "Enter" | "Return" => Some(0xff0d),
        "Esc" | "Escape" => Some(0xff1b),
        "Insert" => Some(0xff63),
        "Delete" => Some(0xffff),
        "Home" => Some(0xff50),
        "End" => Some(0xff57),
        "Pageup" => Some(0xff55),
        "Pagedown" => Some(0xff56),
        "Up" => Some(0xff52),
        "Down" => Some(0xff54),
        "Left" => Some(0xff51),
        "Right" => Some(0xff53),
        "F1" => Some(0xffbe),
        "F2" => Some(0xffbf),
        "F3" => Some(0xffc0),
        "F4" => Some(0xffc1),
        "F5" => Some(0xffc2),
        "F6" => Some(0xffc3),
        "F7" => Some(0xffc4),
        "F8" => Some(0xffc5),
        "F9" => Some(0xffc6),
        "F10" => Some(0xffc7),
        "F11" => Some(0xffc8),
        "F12" => Some(0xffc9),
        _ => None,
    }
}

fn keysym_to_keycode(conn: &RustConnection, target_sym: u32) -> Option<u8> {
    let min_kc = conn.setup().min_keycode;
    let max_kc = conn.setup().max_keycode;
    let count = max_kc.saturating_sub(min_kc).saturating_add(1);
    let mapping = conn.get_keyboard_mapping(min_kc, count).ok()?.reply().ok()?;
    let per = mapping.keysyms_per_keycode as usize;
    if per == 0 {
        return None;
    }
    for (i, chunk) in mapping.keysyms.chunks_exact(per).enumerate() {
        if chunk.iter().any(|&sym| sym == target_sym) {
            return Some(min_kc + i as u8);
        }
    }
    None
}

enum HotkeyCmd {
    Register(String, std::sync::mpsc::Sender<(bool, String)>),
    Unregister,
    Stop,
}

struct X11HotkeyService {
    tx: std::sync::mpsc::Sender<HotkeyCmd>,
}

impl X11HotkeyService {
    fn start(event_tx: mpsc::UnboundedSender<PlatformEvent>) -> Option<Self> {
        let (conn, screen_num) = RustConnection::connect(None).ok()?;
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<HotkeyCmd>();

        std::thread::Builder::new()
            .name("x11-hotkey-loop".into())
            .spawn(move || {
                let root = conn.setup().roots[screen_num].root;
                let _ = conn.change_window_attributes(
                    root,
                    &ChangeWindowAttributesAux::new().event_mask(EventMask::KEY_PRESS),
                );
                let _ = conn.flush();

                let mut active: Option<(u8, u16, String)> = None;
                let lock_masks: [u16; 4] = [
                    0,
                    u16::from(ModMask::LOCK),
                    u16::from(ModMask::M2),
                    u16::from(ModMask::LOCK) | u16::from(ModMask::M2),
                ];
                let ignore_mask = u16::from(ModMask::LOCK) | u16::from(ModMask::M2);
                let raw_fd = conn.stream().as_raw_fd();

                let ungrab_current = |c: &RustConnection, act: &mut Option<(u8, u16, String)>| {
                    if let Some((kc, mm, _)) = act.take() {
                        for lm in lock_masks {
                            let _ = c.ungrab_key(kc, root, ModMask::from(mm | lm));
                        }
                        let _ = c.flush();
                    }
                };

                loop {
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        match cmd {
                            HotkeyCmd::Stop => {
                                ungrab_current(&conn, &mut active);
                                return;
                            }
                            HotkeyCmd::Unregister => {
                                ungrab_current(&conn, &mut active);
                            }
                            HotkeyCmd::Register(hk, reply) => {
                                ungrab_current(&conn, &mut active);
                                let (mods, key_name) = parse_hotkey_string(&hk);
                                if mods.is_empty() || key_name.is_empty() {
                                    let _ = reply.send((false, format!("无效的快捷键格式：{hk}")));
                                    continue;
                                }
                                let Some(sym) = key_name_to_keysym(&key_name) else {
                                    let _ = reply.send((false, format!("X11 无法识别按键：{key_name}")));
                                    continue;
                                };
                                let Some(kc) = keysym_to_keycode(&conn, sym) else {
                                    let _ = reply
                                        .send((false, format!("当前键盘布局未映射按键：{key_name}")));
                                    continue;
                                };
                                let mut mod_mask = 0u16;
                                if mods.contains("ctrl") {
                                    mod_mask |= u16::from(ModMask::CONTROL);
                                }
                                if mods.contains("alt") {
                                    mod_mask |= u16::from(ModMask::M1);
                                }
                                if mods.contains("shift") {
                                    mod_mask |= u16::from(ModMask::SHIFT);
                                }
                                if mods.contains("meta") {
                                    mod_mask |= u16::from(ModMask::M4);
                                }

                                let mut ok = true;
                                for lm in lock_masks {
                                    if conn
                                        .grab_key(
                                            true,
                                            root,
                                            ModMask::from(mod_mask | lm),
                                            kc,
                                            GrabMode::ASYNC,
                                            GrabMode::ASYNC,
                                        )
                                        .is_err()
                                    {
                                        ok = false;
                                    }
                                }
                                let _ = conn.flush();
                                if ok {
                                    active = Some((kc, mod_mask, hk.clone()));
                                    let _ = reply.send((true, format!("X11 全局快捷键 {hk} 已生效")));
                                } else {
                                    let _ = reply.send((
                                        false,
                                        format!("X11 快捷键 {hk} 注册失败，可改用系统快捷键绑定 --toggle"),
                                    ));
                                }
                            }
                        }
                    }

                    let mut pfd = libc::pollfd {
                        fd: raw_fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    unsafe {
                        libc::poll(&mut pfd, 1, 50);
                    }

                    while let Ok(Some(ev)) = conn.poll_for_event() {
                        if let XEvent::KeyPress(kp) = ev
                            && let Some((target_kc, target_mm, ref hk_str)) = active
                        {
                            let clean_state = u16::from(kp.state) & !ignore_mask;
                            if kp.detail == target_kc && (clean_state & target_mm) == target_mm {
                                let _ = event_tx.send(PlatformEvent::HotkeyTriggered(hk_str.clone()));
                            }
                        }
                    }
                }
            })
            .ok()?;

        Some(Self { tx: cmd_tx })
    }

    fn register(&self, hk: &str) -> (bool, String) {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.tx.send(HotkeyCmd::Register(hk.to_string(), tx)).is_err() {
            return (false, "X11 快捷键服务不可用".into());
        }
        rx.recv_timeout(Duration::from_millis(800))
            .unwrap_or_else(|_| (false, "X11 快捷键注册超时".into()))
    }

    fn unregister(&self) {
        let _ = self.tx.send(HotkeyCmd::Unregister);
    }

    fn stop(&self) {
        let _ = self.tx.send(HotkeyCmd::Stop);
    }
}

/// Detect if an X11 compositor (`_NET_WM_CM_S<screen>`) is active.
/// On UOS 1043 / 1060 low-end machines with window effects disabled, this returns `false`
/// so we disable per-pixel window transparency and prevent black borders!
pub fn detect_x11_compositor() -> bool {
    let Ok((conn, screen_num)) = RustConnection::connect(None) else {
        return false;
    };
    let atom_name = format!("_NET_WM_CM_S{screen_num}");
    let Ok(atom) = conn
        .intern_atom(false, atom_name.as_bytes())
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom)
        .ok_or(())
    else {
        return false;
    };
    conn.get_selection_owner(atom)
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some_and(|r| r.owner != x11rb::NONE)
}

pub struct LinuxX11Backend {
    tx: mpsc::UnboundedSender<PlatformEvent>,
    started: AtomicBool,
    has_compositor: bool,
    clip_svc: Mutex<Option<X11ClipboardService>>,
    hotkey_svc: Mutex<Option<X11HotkeyService>>,
    tray: Mutex<Option<LinuxTrayHandle>>,
    ui_conn: Mutex<Option<(RustConnection, usize)>>,
    prev_active_win: Arc<AtomicU32>,
    own_windows: Arc<Mutex<HashSet<Window>>>,
}

impl LinuxX11Backend {
    pub fn new(tx: mpsc::UnboundedSender<PlatformEvent>) -> Self {
        let has_compositor = detect_x11_compositor();
        Self {
            tx,
            started: AtomicBool::new(false),
            has_compositor,
            clip_svc: Mutex::new(None),
            hotkey_svc: Mutex::new(None),
            tray: Mutex::new(None),
            ui_conn: Mutex::new(None),
            prev_active_win: Arc::new(AtomicU32::new(0)),
            own_windows: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    fn with_conn<R>(&self, mut f: impl FnMut(&RustConnection, usize) -> Option<R>) -> Option<R> {
        let mut guard = self.ui_conn.lock().unwrap();
        if guard.is_none() {
            *guard = RustConnection::connect(None).ok();
        }
        let (conn, screen_num) = guard.as_ref()?;
        let res = f(conn, *screen_num);
        if res.is_none() {
            // Reconnect once if X11 connection dropped
            *guard = RustConnection::connect(None).ok();
            let (conn2, screen_num2) = guard.as_ref()?;
            return f(conn2, *screen_num2);
        }
        res
    }
}

fn read_root_active_window(
    conn: &RustConnection,
    root: Window,
    active_atom: Atom,
) -> Option<Window> {
    conn.get_property(false, root, active_atom, AtomEnum::WINDOW, 0, 1)
        .ok()?
        .reply()
        .ok()?
        .value32()
        .and_then(|mut it| it.next())
        .filter(|&w| w != 0 && w != root)
}

fn is_external_x11_window(
    conn: &RustConnection,
    root: Window,
    w: Window,
    own_pid: u32,
    own_windows: Option<&Arc<Mutex<HashSet<Window>>>>,
) -> bool {
    if w == 0 || w == root {
        return false;
    }
    if let Some(own) = own_windows
        && own.lock().unwrap().contains(&w)
    {
        return false;
    }
    let intern = |name: &[u8]| -> Option<Atom> {
        conn.intern_atom(false, name).ok()?.reply().ok().map(|r| r.atom)
    };
    if let Some(net_wm_pid) = intern(b"_NET_WM_PID")
        && let Some(pid) = conn
            .get_property(false, w, net_wm_pid, AtomEnum::CARDINAL, 0, 1)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().and_then(|mut it| it.next()))
        && pid == own_pid
    {
        return false;
    }
    if let Some(wt_atom) = intern(b"_NET_WM_WINDOW_TYPE")
        && let Some(vals) = conn
            .get_property(false, w, wt_atom, AtomEnum::ATOM, 0, 8)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|it| it.collect::<Vec<_>>()))
    {
        let skip_types = [
            intern(b"_NET_WM_WINDOW_TYPE_DOCK"),
            intern(b"_NET_WM_WINDOW_TYPE_DESKTOP"),
            intern(b"_NET_WM_WINDOW_TYPE_UTILITY"),
            intern(b"_NET_WM_WINDOW_TYPE_NOTIFICATION"),
            intern(b"_NET_WM_WINDOW_TYPE_SPLASH"),
            intern(b"_NET_WM_WINDOW_TYPE_POPUP_MENU"),
        ];
        if vals.iter().any(|&a| skip_types.contains(&Some(a))) {
            return false;
        }
    }
    // Filter out UKUI / DDE / GNOME / KDE desktop shells & panels (Kylin ukui-panel / peony-qt-desktop)
    if let Ok(cookie) = conn.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64)
        && let Ok(reply) = cookie.reply()
        && !reply.value.is_empty()
    {
        let low = String::from_utf8_lossy(&reply.value).to_ascii_lowercase();
        if low.split('\0').any(|tok| {
            matches!(
                tok.trim(),
                "jian-note" | "xinchuang-note"
                    | "ukui-panel"
                    | "peony-qt-desktop"
                    | "ukui-sidebar"
                    | "ukui-menu"
                    | "ukui-notification-daemon"
                    | "dde-dock"
                    | "dde-desktop"
                    | "dde-launcher"
                    | "plasmashell"
                    | "xfce4-panel"
                    | "mate-panel"
                    | "nemo-desktop"
            )
        }) {
            return false;
        }
    }
    conn.get_window_attributes(w)
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some_and(|a| a.map_state == MapState::VIEWABLE)
}

fn find_x11_external_window(
    conn: &RustConnection,
    root: Window,
    own_pid: u32,
    own_windows: Option<&Arc<Mutex<HashSet<Window>>>>,
) -> Option<Window> {
    let intern = |name: &[u8]| -> Option<Atom> {
        conn.intern_atom(false, name).ok()?.reply().ok().map(|r| r.atom)
    };
    if let Some(active_atom) = intern(b"_NET_ACTIVE_WINDOW")
        && let Some(active_win) = read_root_active_window(conn, root, active_atom)
        && is_external_x11_window(conn, root, active_win, own_pid, own_windows)
    {
        return Some(active_win);
    }

    if let Some(stack_atom) = intern(b"_NET_CLIENT_LIST_STACKING")
        && let Some(wins) = conn
            .get_property(false, root, stack_atom, AtomEnum::WINDOW, 0, 256)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|it| it.collect::<Vec<_>>()))
    {
        for w in wins.into_iter().rev() {
            if is_external_x11_window(conn, root, w, own_pid, own_windows) {
                return Some(w);
            }
        }
    }
    None
}

/// Obtain an authoritative X11 server timestamp (ICCCM §2.1) so UKWM/Mutter/KWin never
/// reject `_NET_ACTIVE_WINDOW` with focus-stealing prevention!
fn get_x11_server_timestamp(conn: &RustConnection, root: Window) -> u32 {
    let Ok(win) = conn.generate_id() else {
        return x11rb::CURRENT_TIME;
    };
    if conn
        .create_window(
            COPY_DEPTH_FROM_PARENT,
            win,
            root,
            -10,
            -10,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .is_err()
    {
        return x11rb::CURRENT_TIME;
    }
    let prop_atom = conn
        .intern_atom(false, b"JIAN_NOTE_TS_PROP")
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom)
        .unwrap_or(AtomEnum::WM_NAME.into());
    let _ = conn.change_property8(PropMode::APPEND, win, prop_atom, AtomEnum::STRING, &[]);
    let _ = conn.flush();

    let mut ts = x11rb::CURRENT_TIME;
    let deadline = Instant::now() + Duration::from_millis(80);
    let raw_fd = conn.stream().as_raw_fd();
    'outer: while Instant::now() < deadline {
        while let Ok(Some(ev)) = conn.poll_for_event() {
            if let XEvent::PropertyNotify(pev) = ev
                && pev.window == win
            {
                ts = pev.time;
                break 'outer;
            }
        }
        let mut pfd = libc::pollfd {
            fd: raw_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe {
            libc::poll(&mut pfd, 1, 10);
        }
    }
    let _ = conn.destroy_window(win);
    let _ = conn.flush();
    ts
}

impl PlatformBackend for LinuxX11Backend {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            platform_name: "linux-x11".into(),
            display_label: "Linux (X11)".into(),
            session_type: "x11".into(),
            supports_background_clipboard: true,
            clipboard_mode_note:
                "纯 Rust XFixes 信号 + 轻量轮询兜底（零 libX11 依赖，适配 UOS 1043/1060/1070 与银河麒麟 UKUI）"
                    .into(),
            supports_global_hotkey: true,
            hotkey_mode_note: "使用纯 Rust x11rb 原生抓取全局快捷键，并支持 --toggle 命令兜底".into(),
            supports_edge_docking: true,
            edge_docking_note: "支持屏幕左/右/顶部边缘贴边吸附自动隐藏与窗口位置记忆".into(),
            supports_auto_paste: true,
            auto_paste_note: "支持通过纯 Rust XTest / xdotool 模拟 Ctrl+V 自动粘贴".into(),
            supports_screen_capture: true,
            screen_capture_note: "支持 X11 原生截屏扩展接口（V2.0 OCR 可用）".into(),
            has_compositor: self.has_compositor,
        }
    }

    fn start(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        *self.clip_svc.lock().unwrap() = X11ClipboardService::start_with_focus_tracker(
            self.tx.clone(),
            true,
            Some(self.prev_active_win.clone()),
            Some(self.own_windows.clone()),
        );
        *self.hotkey_svc.lock().unwrap() = X11HotkeyService::start(self.tx.clone());
        *self.tray.lock().unwrap() = Some(LinuxTrayHandle::spawn(self.tx.clone()));
    }

    fn set_paused(&self, paused: bool) {
        if let Some(ref svc) = *self.clip_svc.lock().unwrap() {
            svc.set_paused(paused);
        }
    }

    fn sync_clipboard_now(&self) -> Option<ClipboardPayload> {
        self.clip_svc
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|s| s.sync_now())
    }

    fn write_clipboard_text(&self, text: &str) -> bool {
        self.clip_svc
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.write(X11WriteData::Text(text.to_string())))
    }

    fn write_clipboard_item(&self, item: &ClipboardItem, image_path: Option<&Path>) -> bool {
        let data = match item.content_type.as_str() {
            "text" => X11WriteData::Text(item.text_content.clone()),
            "image" => {
                let Some(p) = image_path else { return false };
                let Ok(bytes) = std::fs::read(p) else {
                    return false;
                };
                X11WriteData::ImagePng(bytes)
            }
            "file" => {
                let paths: Vec<String> =
                    serde_json::from_str(&item.text_content).unwrap_or_default();
                if paths.is_empty() {
                    return false;
                }
                X11WriteData::Files(paths)
            }
            _ => return false,
        };
        self.clip_svc
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.write(data))
    }

    fn register_hotkey(&self, hotkey: &str) -> (bool, String) {
        if let Some(ref svc) = *self.hotkey_svc.lock().unwrap() {
            svc.register(hotkey)
        } else {
            (
                false,
                "未连接 X11 快捷键服务，可在系统快捷键设置中绑定 --toggle 命令呼出".into(),
            )
        }
    }

    fn unregister_hotkey(&self) {
        if let Some(ref svc) = *self.hotkey_svc.lock().unwrap() {
            svc.unregister();
        }
    }

    fn remember_previous_foreground(&self) {
        let own_pid = std::process::id();
        if let Some(win) = self.with_conn(|conn, screen_num| {
            let root = conn.setup().roots[screen_num].root;
            find_x11_external_window(conn, root, own_pid, Some(&self.own_windows))
        }) {
            self.prev_active_win.store(win, Ordering::Relaxed);
        }
    }

    fn simulate_paste(&self) -> bool {
        let own_pid = std::process::id();

        // 1. Wait until mouse buttons & modifier keys (click release / Alt+1..9) are physically released
        let wait_start = Instant::now();
        while wait_start.elapsed() < Duration::from_millis(420) {
            let any_down = self
                .with_conn(|conn, screen_num| {
                    let root = conn.setup().roots[screen_num].root;
                    let r = conn.query_pointer(root).ok()?.reply().ok()?;
                    let busy = r.mask.intersects(
                        KeyButMask::BUTTON1
                            | KeyButMask::BUTTON2
                            | KeyButMask::BUTTON3
                            | KeyButMask::CONTROL
                            | KeyButMask::SHIFT
                            | KeyButMask::MOD1
                            | KeyButMask::MOD4,
                    );
                    Some(busy)
                })
                .unwrap_or(false);
            if !any_down {
                break;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        std::thread::sleep(Duration::from_millis(25));

        // 2. Activate target external window cleanly WITHOUT hiding our main window.
        //    CRITICAL for Kylin UKUI (`ukwm`/Mutter) & UOS (`deepin-kwin`):
        //    `source_indication = 2` (Pager) + real X11 server timestamp bypasses WM focus-stealing prevention!
        let mut target_logged: Window = 0;
        let mut active_after: Window = 0;
        if let Ok((conn, screen_num)) = RustConnection::connect(None) {
            let root = conn.setup().roots[screen_num].root;
            let saved = self.prev_active_win.load(Ordering::Relaxed);
            let target = if saved != 0
                && is_external_x11_window(&conn, root, saved, own_pid, Some(&self.own_windows))
            {
                Some(saved)
            } else {
                find_x11_external_window(&conn, root, own_pid, Some(&self.own_windows))
            };
            if let (Some(target_win), Some(active_atom)) = (
                target,
                conn.intern_atom(false, b"_NET_ACTIVE_WINDOW")
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .map(|r| r.atom),
            ) {
                target_logged = target_win;
                let cur_active = read_root_active_window(&conn, root, active_atom).unwrap_or(0);
                let server_ts = get_x11_server_timestamp(&conn, root);

                // Stage A: EWMH Pager activation (source = 2, real server timestamp, current active window)
                let ev = ClientMessageEvent::new(
                    32,
                    target_win,
                    active_atom,
                    [2u32, server_ts, cur_active, 0, 0],
                );
                let _ = conn.send_event(
                    false,
                    root,
                    EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                    ev,
                );
                let _ = conn.flush();

                let mut switched = false;
                let focus_wait = Instant::now();
                while focus_wait.elapsed() < Duration::from_millis(120) {
                    if let Some(cur) = read_root_active_window(&conn, root, active_atom) {
                        active_after = cur;
                        if cur == target_win {
                            switched = true;
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(12));
                }

                // Stage B: Fallback with timestamp=0 pager message + direct XSetInputFocus
                if !switched {
                    let ev2 = ClientMessageEvent::new(
                        32,
                        target_win,
                        active_atom,
                        [2u32, 0, cur_active, 0, 0],
                    );
                    let _ = conn.send_event(
                        false,
                        root,
                        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                        ev2,
                    );
                    let _ = conn.set_input_focus(InputFocus::PARENT, target_win, server_ts);
                    let _ = conn.flush();

                    let focus_wait2 = Instant::now();
                    while focus_wait2.elapsed() < Duration::from_millis(100) {
                        if let Some(cur) = read_root_active_window(&conn, root, active_atom) {
                            active_after = cur;
                            if cur == target_win {
                                switched = true;
                                break;
                            }
                        }
                        std::thread::sleep(Duration::from_millis(12));
                    }
                }

                // Stage C: Optional xdotool helper fallback if WM ignored raw X11 messages
                if !switched {
                    let _ = Command::new("xdotool")
                        .args(["windowactivate", "--sync", &target_win.to_string()])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    if let Some(cur) = read_root_active_window(&conn, root, active_atom) {
                        active_after = cur;
                    }
                }
            }
        }
        // Allow Qt/GTK/WPS/fcitx inner input field to settle focus
        std::thread::sleep(Duration::from_millis(55));

        // 3. Send Ctrl+V via pure-Rust XTest with 15ms inter-key pacing so fcitx/Qt/WPS never drop it
        let mut xtest_ok = false;
        if let Ok((conn, screen_num)) = RustConnection::connect(None) {
            let root = conn.setup().roots[screen_num].root;
            let has_xtest = xtest::get_version(&conn, 2, 2)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some();
            if has_xtest
                && let (Some(ctrl_kc), Some(v_kc)) = (
                    keysym_to_keycode(&conn, 0xffe3), // XK_Control_L
                    keysym_to_keycode(&conn, b'v' as u32),
                )
            {
                let mut ok = xtest::fake_input(&conn, KEY_PRESS_EVENT, ctrl_kc, 0, root, 0, 0, 0)
                    .is_ok()
                    && conn.flush().is_ok();
                if ok {
                    std::thread::sleep(Duration::from_millis(15));
                    ok = xtest::fake_input(&conn, KEY_PRESS_EVENT, v_kc, 0, root, 0, 0, 0).is_ok()
                        && conn.flush().is_ok();
                }
                if ok {
                    std::thread::sleep(Duration::from_millis(18));
                    ok = xtest::fake_input(&conn, KEY_RELEASE_EVENT, v_kc, 0, root, 0, 0, 0)
                        .is_ok()
                        && conn.flush().is_ok();
                }
                std::thread::sleep(Duration::from_millis(15));
                let rel_ctrl =
                    xtest::fake_input(&conn, KEY_RELEASE_EVENT, ctrl_kc, 0, root, 0, 0, 0).is_ok()
                        && conn.flush().is_ok();
                xtest_ok = ok && rel_ctrl;
            }
        }
        logger::log_info(format!(
            "X11 auto-paste: target=0x{target_logged:x} active_after=0x{active_after:x} xtest_ok={xtest_ok}"
        ));
        if xtest_ok {
            return true;
        }
        // Fallback: xdotool if XTest unavailable
        Command::new("xdotool")
            .args(["key", "--clearmodifiers", "ctrl+v"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn send_notification(&self, title: &str, body: &str) {
        send_linux_notification(title, body);
    }

    fn play_alert_sound(&self) {
        // Pure-Rust X11 bell + PulseAudio/PipeWire sound theme fallback
        if let Ok((conn, _)) = RustConnection::connect(None) {
            let _ = conn.bell(40);
            let _ = conn.flush();
        }
        play_linux_alert_sound();
    }

    fn set_tray_paused(&self, paused: bool) {
        if let Some(ref t) = *self.tray.lock().unwrap() {
            t.set_paused(paused);
        }
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.with_conn(|conn, screen_num| {
            let root = conn.setup().roots[screen_num].root;
            let reply = conn.query_pointer(root).ok()?.reply().ok()?;
            Some((reply.root_x as i32, reply.root_y as i32))
        })
    }

    fn work_area(&self) -> (i32, i32, i32, i32) {
        self.with_conn(|conn, screen_num| {
            let screen = &conn.setup().roots[screen_num];
            let root = screen.root;
            if let Some(atom_reply) = conn
                .intern_atom(false, b"_NET_WORKAREA")
                .ok()
                .and_then(|c| c.reply().ok())
                && let Some(prop) = conn
                    .get_property(false, root, atom_reply.atom, AtomEnum::CARDINAL, 0, 4)
                    .ok()
                    .and_then(|c| c.reply().ok())
                && prop.value.len() >= 16
            {
                let x = u32::from_ne_bytes(prop.value[0..4].try_into().unwrap()) as i32;
                let y = u32::from_ne_bytes(prop.value[4..8].try_into().unwrap()) as i32;
                let w = u32::from_ne_bytes(prop.value[8..12].try_into().unwrap()) as i32;
                let h = u32::from_ne_bytes(prop.value[12..16].try_into().unwrap()) as i32;
                if w > 200 && h > 200 {
                    return Some((x, y, w, h));
                }
            }
            Some((
                0,
                0,
                screen.width_in_pixels as i32,
                screen.height_in_pixels as i32,
            ))
        })
        .unwrap_or((0, 0, 1280, 720))
    }

    fn work_area_for_point(&self, px: i32, py: i32) -> (i32, i32, i32, i32) {
        let base = self.work_area();
        if let Some(mon) = self.with_conn(|conn, screen_num| {
            let root = conn.setup().roots[screen_num].root;
            let res = randr::get_screen_resources_current(conn, root)
                .ok()?
                .reply()
                .ok()?;
            for &crtc in &res.crtcs {
                if let Some(info) = randr::get_crtc_info(conn, crtc, res.config_timestamp)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    && info.width > 200
                    && info.height > 200
                {
                    let mx = info.x as i32;
                    let my = info.y as i32;
                    let mw = info.width as i32;
                    let mh = info.height as i32;
                    if px >= mx && px < mx + mw && py >= my && py < my + mh {
                        // Intersect monitor rect with desktop _NET_WORKAREA to respect panels/docks
                        let l = mx.max(base.0);
                        let t = my.max(base.1);
                        let r = (mx + mw).min(base.0 + base.2);
                        let b = (my + mh).min(base.1 + base.3);
                        if r - l > 200 && b - t > 200 {
                            return Some((l, t, r - l, b - t));
                        }
                        return Some((mx, my, mw, mh));
                    }
                }
            }
            None
        }) {
            return mon;
        }
        base
    }

    fn window_rect(&self, raw_window_id: u64) -> Option<(i32, i32, i32, i32)> {
        if raw_window_id == 0 {
            return None;
        }
        let win = raw_window_id as Window;
        self.with_conn(|conn, screen_num| {
            let root = conn.setup().roots[screen_num].root;
            let geom = conn.get_geometry(win).ok()?.reply().ok()?;
            let pos = conn.translate_coordinates(win, root, 0, 0).ok()?.reply().ok()?;
            Some((
                pos.dst_x as i32,
                pos.dst_y as i32,
                geom.width as i32,
                geom.height as i32,
            ))
        })
    }

    fn set_window_pos_physical(&self, raw_window_id: u64, x: i32, y: i32) {
        if raw_window_id == 0 {
            return;
        }
        let win = raw_window_id as Window;
        let _ = self.with_conn(|conn, _| {
            let _ = conn.configure_window(win, &ConfigureWindowAux::new().x(x).y(y));
            let _ = conn.flush();
            Some(())
        });
    }

    fn set_window_rect_physical(&self, raw_window_id: u64, x: i32, y: i32, w: i32, h: i32) {
        if raw_window_id == 0 {
            return;
        }
        let win = raw_window_id as Window;
        let _ = self.with_conn(|conn, _| {
            let _ = conn.configure_window(
                win,
                &ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(w.max(4) as u32)
                    .height(h.max(4) as u32),
            );
            let _ = conn.flush();
            Some(())
        });
    }

    fn is_left_mouse_down(&self) -> bool {
        self.with_conn(|conn, screen_num| {
            let root = conn.setup().roots[screen_num].root;
            let reply = conn.query_pointer(root).ok()?.reply().ok()?;
            Some(reply.mask.contains(KeyButMask::BUTTON1))
        })
        .unwrap_or(false)
    }

    fn set_window_always_on_top(&self, raw_window_id: u64, always_on_top: bool) {
        if raw_window_id == 0 {
            return;
        }
        let win = raw_window_id as Window;
        let _ = self.with_conn(|conn, screen_num| {
            let root = conn.setup().roots[screen_num].root;
            let net_wm_state = conn
                .intern_atom(false, b"_NET_WM_STATE")
                .ok()?
                .reply()
                .ok()?
                .atom;
            let state_above = conn
                .intern_atom(false, b"_NET_WM_STATE_ABOVE")
                .ok()?
                .reply()
                .ok()?
                .atom;
            let action = if always_on_top { 1u32 } else { 0u32 };
            let ev = ClientMessageEvent::new(32, win, net_wm_state, [action, state_above, 0, 1, 0]);
            let _ = conn.send_event(
                false,
                root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ev,
            );
            let _ = conn.flush();
            Some(())
        });
    }

    fn register_own_window(&self, raw_window_id: u64) {
        if raw_window_id != 0 {
            self.own_windows.lock().unwrap().insert(raw_window_id as Window);
        }
    }

    fn unregister_own_window(&self, raw_window_id: u64) {
        if raw_window_id != 0 {
            self.own_windows
                .lock()
                .unwrap()
                .remove(&(raw_window_id as Window));
        }
    }

    fn set_window_skip_taskbar(&self, raw_window_id: u64, always_on_top: bool) {
        if raw_window_id == 0 {
            return;
        }
        let Ok((conn, screen_num)) = RustConnection::connect(None) else {
            return;
        };
        let root = conn.setup().roots[screen_num].root;
        let win = raw_window_id as Window;
        let intern = |name: &[u8]| -> Option<Atom> {
            conn.intern_atom(false, name).ok()?.reply().ok().map(|r| r.atom)
        };

        let is_mapped = conn
            .get_window_attributes(win)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|r| r.map_state == MapState::VIEWABLE);

        // 1. Mark floating sticky note as _NET_WM_WINDOW_TYPE_UTILITY (same as Qt::Tool),
        //    BEFORE MapWindow so UKUI (ukwm/marco/ukui-panel), DDE (deepin-kwin/dde-dock),
        //    KWin, and Xfwm4 exclude it from the taskbar while preserving keyboard & IME focus.
        if let (Some(wm_type), Some(type_utility)) = (
            intern(b"_NET_WM_WINDOW_TYPE"),
            intern(b"_NET_WM_WINDOW_TYPE_UTILITY"),
        ) {
            let _ = conn.change_property32(
                PropMode::REPLACE,
                win,
                wm_type,
                AtomEnum::ATOM,
                &[type_utility],
            );
        }

        let (Some(net_wm_state), Some(skip_taskbar), Some(skip_pager)) = (
            intern(b"_NET_WM_STATE"),
            intern(b"_NET_WM_STATE_SKIP_TASKBAR"),
            intern(b"_NET_WM_STATE_SKIP_PAGER"),
        ) else {
            let _ = conn.flush();
            let _ = conn.get_input_focus().ok().and_then(|c| c.reply().ok());
            return;
        };
        let state_above = intern(b"_NET_WM_STATE_ABOVE");

        // 2. Write _NET_WM_STATE property directly (handles pre-map windows per EWMH spec,
        //    including _NET_WM_STATE_SKIP_TASKBAR, _NET_WM_STATE_SKIP_PAGER, and _NET_WM_STATE_ABOVE).
        let mut states: Vec<Atom> = conn
            .get_property(false, win, net_wm_state, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|it| it.collect()))
            .unwrap_or_default();
        if !states.contains(&skip_taskbar) {
            states.push(skip_taskbar);
        }
        if !states.contains(&skip_pager) {
            states.push(skip_pager);
        }
        if let Some(above) = state_above {
            if always_on_top {
                if !states.contains(&above) {
                    states.push(above);
                }
            } else {
                states.retain(|&a| a != above);
            }
        }
        let _ = conn.change_property32(
            PropMode::REPLACE,
            win,
            net_wm_state,
            AtomEnum::ATOM,
            &states,
        );

        // 3. For already-mapped windows, send separate EWMH _NET_WM_STATE ClientMessages
        //    (some legacy Marco/Metacity/UKWM forks only read data[1] and ignore data[2]).
        if is_mapped {
            for atom in [skip_taskbar, skip_pager] {
                let ev = ClientMessageEvent::new(32, win, net_wm_state, [1u32, atom, 0, 1, 0]);
                let _ = conn.send_event(
                    false,
                    root,
                    EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                    ev,
                );
            }
            if let Some(above) = state_above {
                let action = if always_on_top { 1u32 } else { 0u32 };
                let ev = ClientMessageEvent::new(32, win, net_wm_state, [action, above, 0, 1, 0]);
                let _ = conn.send_event(
                    false,
                    root,
                    EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                    ev,
                );
            }
        }

        // Synchronous X11 round-trip guarantees properties are committed on the X server
        // BEFORE winit sends MapWindow!
        let _ = conn.flush();
        let _ = conn.get_input_focus().ok().and_then(|c| c.reply().ok());
    }

    fn apply_rounded_window_shape(&self, raw_window_id: u64, radius_px: f32, scale_factor: f32) {
        if raw_window_id == 0 {
            return;
        }
        let Ok((conn, _screen_num)) = RustConnection::connect(None) else {
            return;
        };
        let win = raw_window_id as Window;
        let Ok(geom_cookie) = conn.get_geometry(win) else {
            return;
        };
        let Ok(geom) = geom_cookie.reply() else {
            return;
        };

        // When a compositor is running AND the window uses a true 32-bit ARGB visual,
        // per-pixel alpha compositing renders smooth anti-aliased rounded corners natively
        // without needing a 1-bit SHAPE clip mask.
        if self.has_compositor && geom.depth == 32 {
            return;
        }

        let w = geom.width as i32;
        let h = geom.height as i32;
        if w <= 2 || h <= 2 {
            return;
        }

        let r_f = (radius_px * scale_factor.max(0.5)).max(0.0);
        let r = (r_f.round() as i32).min(w / 2).min(h / 2);
        if r <= 0 {
            let _ = shape::mask(&conn, shape::SO::SET, shape::SK::BOUNDING, win, 0, 0, x11rb::NONE);
            let _ = shape::mask(&conn, shape::SO::SET, shape::SK::INPUT, win, 0, 0, x11rb::NONE);
            let _ = conn.flush();
            return;
        }

        // Build exact horizontal scanline rectangles for a crisp rounded rectangle
        let mut rects: Vec<Rectangle> = Vec::with_capacity((r as usize) * 2 + 1);
        let rf = r as f32;
        for y in 0..r {
            let dy = rf - (y as f32 + 0.5);
            let dx = (rf * rf - dy * dy).max(0.0).sqrt();
            let inset = (rf - dx).floor().max(0.0) as i32;
            let rw = (w - inset * 2).max(1);
            rects.push(Rectangle {
                x: inset as i16,
                y: y as i16,
                width: rw as u16,
                height: 1,
            });
        }
        if h > r * 2 {
            rects.push(Rectangle {
                x: 0,
                y: r as i16,
                width: w as u16,
                height: (h - r * 2) as u16,
            });
        }
        for i in 0..r {
            let y = h - r + i;
            let dy = i as f32 + 0.5;
            let dx = (rf * rf - dy * dy).max(0.0).sqrt();
            let inset = (rf - dx).floor().max(0.0) as i32;
            let rw = (w - inset * 2).max(1);
            rects.push(Rectangle {
                x: inset as i16,
                y: y as i16,
                width: rw as u16,
                height: 1,
            });
        }

        let _ = shape::rectangles(
            &conn,
            shape::SO::SET,
            shape::SK::BOUNDING,
            ClipOrdering::YX_BANDED,
            win,
            0,
            0,
            &rects,
        );
        let _ = shape::rectangles(
            &conn,
            shape::SO::SET,
            shape::SK::INPUT,
            ClipOrdering::YX_BANDED,
            win,
            0,
            0,
            &rects,
        );
        let _ = conn.flush();
    }

    fn cleanup(&self) {
        if let Some(svc) = self.clip_svc.lock().unwrap().take() {
            svc.stop();
        }
        if let Some(hk) = self.hotkey_svc.lock().unwrap().take() {
            hk.stop();
        }
        if let Some(tray) = self.tray.lock().unwrap().take() {
            tray.shutdown();
        }
    }
}
