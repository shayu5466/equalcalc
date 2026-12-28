//! UI Automation caret lookup for editors that draw their own caret
//! (Chromium/Electron based apps never expose a Win32 `hwndCaret`:
//! Chrome, Edge, VSCode, ...).
//!
//! The cross-process COM query runs on a dedicated MTA worker thread so a
//! hung or slow target application can never block the UI thread. The caller
//! waits at most ~120ms; any failure, timeout, or late reply is a silent miss
//! and the caller falls back to its normal fallback chain. Nothing here may
//! panic: this module runs in a `panic = "abort"` process.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::OnceLock;
use std::time::Duration;

use windows::core::{BOOL, Interface};
use windows::Win32::Foundation::RECT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayUnaccessData,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationTextPattern2, IUIAutomationTextRange, UIA_TextPattern2Id, UIA_TextPatternId,
};

/// Upper bound for how long the UI thread may wait for the UIA worker
/// (well under the ~150ms budget for the whole bubble show path).
const REQUEST_TIMEOUT_MS: u64 = 120;
/// Sanity limits, matching the GetGUIThreadInfo caret validation in bubble.rs.
const MAX_CARET_H: i32 = 300;
const MAX_COORD: i32 = 30000;

struct CaretRequest {
    reply: Sender<Option<RECT>>,
}

static WORKER: OnceLock<Sender<CaretRequest>> = OnceLock::new();

/// Screen coordinates of the focused element's caret, or `None` on any
/// failure. Must only be called from the UI thread (bubble show path).
/// Blocks at most `REQUEST_TIMEOUT_MS`; never panics.
pub fn focused_caret_rect() -> Option<RECT> {
    let tx = WORKER.get_or_init(spawn_worker);
    let (reply_tx, reply_rx) = channel();
    // A dead/busy worker (send fails) is a normal miss, not an error.
    if tx.send(CaretRequest { reply: reply_tx }).is_err() {
        return None;
    }
    match reply_rx.recv_timeout(Duration::from_millis(REQUEST_TIMEOUT_MS)) {
        Ok(rect) => rect,
        // Timeout: the worker may still reply later into a dropped receiver.
        Err(_) => None,
    }
}

/// Lazily start the single MTA worker thread (once per process).
fn spawn_worker() -> Sender<CaretRequest> {
    let (tx, rx) = channel();
    // If the thread cannot be spawned the channel stays dead: every
    // request then times out, which degrades to the mouse fallback.
    let _ = std::thread::Builder::new()
        .name("equalcalc-uia".to_string())
        .spawn(move || worker_loop(rx));
    tx
}

fn worker_loop(rx: Receiver<CaretRequest>) {
    unsafe {
        // MTA once for the whole process lifetime; S_FALSE (already
        // initialized) counts as success and we keep the apartment.
        let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let mut automation: Option<IUIAutomation> = None;
        while let Ok(req) = rx.recv() {
            let mut answer = None;
            if com_ok {
                if automation.is_none() {
                    automation =
                        CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok();
                }
                if let Some(uia) = automation.as_ref() {
                    answer = focused_caret_rect_impl(uia);
                }
            }
            // A late send (caller timed out) simply fails into a dropped rx.
            let _ = req.reply.send(answer);
        }
        if com_ok {
            CoUninitialize();
        }
    }
}

unsafe fn focused_caret_rect_impl(uia: &IUIAutomation) -> Option<RECT> {
    let el: IUIAutomationElement = uia.GetFocusedElement().ok()?;
    // Candidate ranges in priority order: TextPattern2::GetCaretRange (the
    // caret's own collapsed range), then the first selection range from
    // TextPattern2 or plain TextPattern (some providers, e.g. the Win11
    // notepad RichEdit, only expose v1). A candidate whose rect is missing
    // or degenerate (Chromium's GetCaretRange returns an empty array when
    // the focused element holds no editable caret) falls through to the
    // next: a collapsed selection rect is exactly the caret position.
    let mut candidates: Vec<IUIAutomationTextRange> = Vec::with_capacity(2);
    if let Ok(p2) = el.GetCurrentPattern(UIA_TextPattern2Id) {
        if let Ok(tp2) = p2.cast::<IUIAutomationTextPattern2>() {
            let mut active = BOOL(0);
            if let Ok(r) = tp2.GetCaretRange(&mut active) {
                candidates.push(r);
            }
        }
    }
    if let Some(r) = first_selection(&el) {
        candidates.push(r);
    }
    for range in candidates {
        if let Ok(sa) = range.GetBoundingRectangles() {
            let rect = first_rect_from_safearray(sa);
            let _ = SafeArrayDestroy(sa);
            if let Some(rc) = rect.and_then(sanitize) {
                return Some(rc);
            }
        }
    }
    None
}

/// First selection range via TextPattern2 or plain TextPattern.
unsafe fn first_selection(el: &IUIAutomationElement) -> Option<IUIAutomationTextRange> {
    for pat in [UIA_TextPattern2Id, UIA_TextPatternId] {
        let Ok(p) = el.GetCurrentPattern(pat) else { continue };
        if let Ok(tp2) = p.cast::<IUIAutomationTextPattern2>() {
            if let Ok(sel) = tp2.GetSelection() {
                if let Ok(r) = sel.GetElement(0) {
                    return Some(r);
                }
            }
        }
        if let Ok(tp1) = p.cast::<IUIAutomationTextPattern>() {
            if let Ok(sel) = tp1.GetSelection() {
                if let Ok(r) = sel.GetElement(0) {
                    return Some(r);
                }
            }
        }
    }
    None
}

/// Decode the first rect (left, top, width, height as f64) from the
/// SAFEARRAY returned by `IUIAutomationTextRange::GetBoundingRectangles`.
unsafe fn first_rect_from_safearray(sa: *mut SAFEARRAY) -> Option<RECT> {
    if sa.is_null() || SafeArrayGetDim(sa) != 1 {
        return None;
    }
    let lb = SafeArrayGetLBound(sa, 1).ok()?;
    let ub = SafeArrayGetUBound(sa, 1).ok()?;
    if ub - lb + 1 < 4 {
        return None;
    }
    let mut data: *mut core::ffi::c_void = core::ptr::null_mut();
    if SafeArrayAccessData(sa, &mut data).is_err() || data.is_null() {
        return None;
    }
    let vals = data as *const f64;
    let (l, t, w, h) = (
        *vals.offset(0),
        *vals.offset(1),
        *vals.offset(2),
        *vals.offset(3),
    );
    let _ = SafeArrayUnaccessData(sa);
    if !(l.is_finite() && t.is_finite() && w.is_finite() && h.is_finite()) {
        return None;
    }
    Some(RECT {
        left: l as i32,
        top: t as i32,
        right: (l + w) as i32,
        bottom: (t + h) as i32,
    })
}

/// Hysteresis identical to the system caret path: reject off-screen or
/// absurd rects, widen zero-width carets so callers get a usable rect.
fn sanitize(rc: RECT) -> Option<RECT> {
    let h = rc.bottom - rc.top;
    if h <= 0 || h > MAX_CARET_H || rc.right < rc.left {
        return None;
    }
    if rc.left <= -MAX_COORD
        || rc.top <= -MAX_COORD
        || rc.right >= MAX_COORD
        || rc.bottom >= MAX_COORD
    {
        return None;
    }
    Some(RECT {
        right: rc.right.max(rc.left + 2),
        ..rc
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_rejects_absurd_rects() {
        let good = RECT { left: 100, top: 200, right: 102, bottom: 220 };
        assert_eq!(sanitize(good), Some(good));
        // zero width is widened to 2px
        let zero_w = RECT { left: 100, top: 200, right: 100, bottom: 220 };
        assert_eq!(
            sanitize(zero_w),
            Some(RECT { left: 100, top: 200, right: 102, bottom: 220 })
        );
        // inverted / empty
        assert_eq!(sanitize(RECT { left: 50, top: 60, right: 40, bottom: 80 }), None);
        assert_eq!(sanitize(RECT { left: 50, top: 60, right: 52, bottom: 60 }), None);
        // too tall (off-limit caret height)
        assert_eq!(
            sanitize(RECT { left: 10, top: 10, right: 12, bottom: 10 + MAX_CARET_H + 1 }),
            None
        );
        // far off-screen
        assert_eq!(
            sanitize(RECT { left: -50000, top: 10, right: -49998, bottom: 30 }),
            None
        );
        assert_eq!(
            sanitize(RECT { left: 40000, top: 10, right: 40002, bottom: 30 }),
            None
        );
    }

    #[test]
    fn focused_caret_query_is_bounded_and_never_panics() {
        // On a test machine there may be no UIA provider at all; either way
        // the call must return quickly (well under the 500ms guard) without
        // deadlocking or panicking, and must not crash the process.
        let t0 = std::time::Instant::now();
        let _ = focused_caret_rect();
        assert!(t0.elapsed() < Duration::from_millis(500));
    }
}
