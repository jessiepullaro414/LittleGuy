//! UI Automation for the chat bubble, so screen readers (Narrator, NVDA,
//! JAWS) can read it. The bubble is drawn with Direct2D, so without this only
//! the native input box is visible to them.
//!
//! The panel window answers `WM_GETOBJECT` with a fragment root whose
//! children are the messages ("You: ..." / "Little Guy: ..."), with their
//! on-screen rectangles. New replies and notes are also announced with a UIA
//! notification event, so a screen reader speaks them without the user
//! having to navigate.
//!
//! UIA may call providers on any thread, so they read a snapshot ([`Model`])
//! behind a mutex instead of the panel's thread-local state. The snapshot is
//! refreshed only while a UIA client is listening (`UiaClientsAreListening`),
//! so this costs nothing otherwise.

#![allow(non_upper_case_globals)] // the Windows UIA constants are matched by name

use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use windows::core::{implement, Error, Interface, Result, BSTR, HRESULT};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows_core::IUnknownImpl;

/// What the providers expose; client rectangles are in DIPs.
#[derive(Default)]
struct Model {
    hwnd: isize,
    scale: f32,
    /// Bumped when the messages are replaced, so stale children go away.
    generation: u64,
    items: Vec<(String, [f32; 4])>,
}

fn model() -> &'static Arc<Mutex<Model>> {
    static M: std::sync::OnceLock<Arc<Mutex<Model>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

thread_local! {
    static ROOT: RefCell<Option<IRawElementProviderSimple>> = const { RefCell::new(None) };
}

/// True when a screen reader or another UIA client is listening.
pub fn listening() -> bool {
    unsafe { UiaClientsAreListening().as_bool() }
}

/// Refresh the snapshot (call after layout or scroll changes). `items` is
/// only evaluated when a client is listening.
pub fn sync(
    hwnd: HWND,
    scale: f32,
    replaced: bool,
    items: impl FnOnce() -> Vec<(String, [f32; 4])>,
) {
    if listening() {
        sync_now(hwnd, scale, replaced, items);
    }
}

/// Like [`sync`], but always (a client is asking for the tree right now).
pub fn sync_now(
    hwnd: HWND,
    scale: f32,
    replaced: bool,
    items: impl FnOnce() -> Vec<(String, [f32; 4])>,
) {
    if let Ok(mut m) = model().lock() {
        m.hwnd = hwnd.0 as isize;
        m.scale = scale;
        if replaced {
            m.generation += 1;
        }
        m.items = items();
    }
}

/// `WM_GETOBJECT` for the panel: hand UIA the root provider.
pub fn on_getobject(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if lp.0 as i32 != UiaRootObjectId {
        return None;
    }
    if let Ok(mut m) = model().lock() {
        m.hwnd = hwnd.0 as isize;
    }
    let root = ROOT.with(|r| r.borrow_mut().get_or_insert_with(|| Root.into()).clone());
    Some(unsafe { UiaReturnRawElementProvider(hwnd, wp, lp, &root) })
}

/// Speak `text` (a finished reply or a note) through the screen reader.
pub fn announce(text: &str) {
    if !listening() {
        return;
    }
    let plain = plain_text(text);
    if plain.is_empty() {
        return;
    }
    ROOT.with(|r| {
        if let Some(root) = r.borrow().as_ref() {
            unsafe {
                let _ = UiaRaiseNotificationEvent(
                    root,
                    NotificationKind_ActionCompleted,
                    NotificationProcessing_ImportantAll,
                    &BSTR::from(plain.as_str()),
                    &BSTR::from("LittleGuy.Reply"),
                );
            }
        }
    });
}

/// `WM_GETOBJECT` for the input box: an override provider that gives the
/// native EDIT a name, the Edit control type and a Value pattern (its own
/// default representation is an unnamed pane).
pub fn on_edit_getobject(edit: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if lp.0 as i32 != UiaRootObjectId {
        return None;
    }
    let p: IRawElementProviderSimple = EditBox {
        hwnd: edit.0 as isize,
    }
    .into();
    Some(unsafe { UiaReturnRawElementProvider(edit, wp, lp, &p) })
}

#[implement(IRawElementProviderSimple, IValueProvider)]
struct EditBox {
    hwnd: isize,
}

impl EditBox_Impl {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }
}

impl IRawElementProviderSimple_Impl for EditBox_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, id: UIA_PATTERN_ID) -> Result<windows::core::IUnknown> {
        if id == UIA_ValuePatternId {
            let me: IRawElementProviderSimple = self.to_interface();
            me.cast()
        } else {
            Err(Error::empty())
        }
    }
    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        Ok(match id {
            UIA_NamePropertyId => VARIANT::from(BSTR::from("Message Little Guy")),
            UIA_ControlTypePropertyId => VARIANT::from(UIA_EditControlTypeId.0),
            UIA_IsKeyboardFocusablePropertyId => VARIANT::from(true),
            UIA_IsValuePatternAvailablePropertyId => VARIANT::from(true),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        unsafe { UiaHostProviderFromHwnd(self.hwnd()) }
    }
}

impl IValueProvider_Impl for EditBox_Impl {
    fn SetValue(&self, val: &windows::core::PCWSTR) -> Result<()> {
        unsafe { windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(self.hwnd(), *val) }
    }
    fn Value(&self) -> Result<BSTR> {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};
        unsafe {
            let n = GetWindowTextLengthW(self.hwnd()).max(0) as usize;
            let mut buf = vec![0u16; n + 1];
            let got = GetWindowTextW(self.hwnd(), &mut buf).max(0) as usize;
            Ok(BSTR::from_wide(&buf[..got]))
        }
    }
    fn IsReadOnly(&self) -> Result<windows::core::BOOL> {
        Ok(false.into())
    }
}

/// Called when the panel is destroyed.
pub fn release(hwnd: HWND) {
    ROOT.with(|r| r.borrow_mut().take());
    unsafe {
        let _ = UiaReturnRawElementProvider(hwnd, WPARAM(0), LPARAM(0), None);
    }
}

/// Markdown source to something worth speaking: markers dropped, whitespace folded.
pub fn plain_text(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    for line in md.lines() {
        let l = line.trim_start_matches(['#', '>', ' ']).trim();
        let l = l
            .strip_prefix("- ")
            .or_else(|| l.strip_prefix("* "))
            .unwrap_or(l);
        if l.starts_with("```") || l.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(l.chars().filter(|c| !matches!(c, '*' | '`' | '_')));
    }
    out
}

/// The element is no longer there (the messages were replaced).
fn gone() -> Error {
    Error::from(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

fn snapshot<R>(f: impl FnOnce(&Model) -> R) -> Result<R> {
    model().lock().map(|m| f(&m)).map_err(|_| gone())
}

fn screen_rect(m: &Model, r: [f32; 4]) -> UiaRect {
    let mut p = POINT::default();
    unsafe {
        let _ = ClientToScreen(HWND(m.hwnd as *mut _), &mut p);
    }
    let s = f64::from(m.scale);
    UiaRect {
        left: f64::from(p.x) + f64::from(r[0]) * s,
        top: f64::from(p.y) + f64::from(r[1]) * s,
        width: f64::from(r[2] - r[0]) * s,
        height: f64::from(r[3] - r[1]) * s,
    }
}

fn node(index: usize) -> Result<IRawElementProviderFragment> {
    let (len, generation) = snapshot(|m| (m.items.len(), m.generation))?;
    if index >= len {
        return Err(Error::empty());
    }
    Ok(Node { index, generation }.into())
}

fn root_fragment() -> Result<IRawElementProviderFragmentRoot> {
    ROOT.with(|r| r.borrow().clone())
        .map(|s| s.cast())
        .unwrap_or_else(|| Ok(Root.into()))
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot
)]
struct Root;

impl IRawElementProviderSimple_Impl for Root_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<windows::core::IUnknown> {
        Err(Error::empty())
    }
    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        Ok(match id {
            UIA_NamePropertyId => VARIANT::from(BSTR::from("Little Guy chat")),
            UIA_ControlTypePropertyId => VARIANT::from(UIA_PaneControlTypeId.0),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        let hwnd = snapshot(|m| m.hwnd)?;
        unsafe { UiaHostProviderFromHwnd(HWND(hwnd as *mut _)) }
    }
}

impl IRawElementProviderFragment_Impl for Root_Impl {
    fn Navigate(&self, dir: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let len = snapshot(|m| m.items.len())?;
        match dir {
            NavigateDirection_FirstChild if len > 0 => node(0),
            NavigateDirection_LastChild if len > 0 => node(len - 1),
            _ => Err(Error::empty()),
        }
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        Ok(UiaRect::default())
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        root_fragment()
    }
}

impl IRawElementProviderFragmentRoot_Impl for Root_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let hit = snapshot(|m| {
            m.items.iter().position(|(_, r)| {
                let s = screen_rect(m, *r);
                x >= s.left && x < s.left + s.width && y >= s.top && y < s.top + s.height
            })
        })?;
        match hit {
            Some(i) => node(i),
            None => Err(Error::empty()),
        }
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        Err(Error::empty())
    }
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment)]
struct Node {
    index: usize,
    generation: u64,
}

impl Node_Impl {
    fn item<R>(&self, f: impl FnOnce(&Model, &(String, [f32; 4])) -> R) -> Result<R> {
        snapshot(|m| {
            (m.generation == self.generation)
                .then(|| m.items.get(self.index).map(|it| f(m, it)))
                .flatten()
        })?
        .ok_or_else(gone)
    }
}

impl IRawElementProviderSimple_Impl for Node_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<windows::core::IUnknown> {
        Err(Error::empty())
    }
    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        Ok(match id {
            UIA_NamePropertyId => VARIANT::from(BSTR::from(self.item(|_, it| it.0.clone())?)),
            UIA_ControlTypePropertyId => VARIANT::from(UIA_TextControlTypeId.0),
            UIA_LocalizedControlTypePropertyId => VARIANT::from(BSTR::from("message")),
            UIA_IsKeyboardFocusablePropertyId => VARIANT::from(false),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        Err(Error::empty())
    }
}

impl IRawElementProviderFragment_Impl for Node_Impl {
    fn Navigate(&self, dir: NavigateDirection) -> Result<IRawElementProviderFragment> {
        match dir {
            NavigateDirection_Parent => root_fragment()?.cast(),
            NavigateDirection_NextSibling => node(self.index + 1),
            NavigateDirection_PreviousSibling if self.index > 0 => node(self.index - 1),
            _ => Err(Error::empty()),
        }
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        let ids = [
            UiaAppendRuntimeId as i32,
            self.generation as i32,
            self.index as i32 + 1,
        ];
        unsafe {
            let sa = SafeArrayCreateVector(VT_I4, 0, ids.len() as u32);
            if sa.is_null() {
                return Err(Error::from(windows::Win32::Foundation::E_OUTOFMEMORY));
            }
            for (i, v) in ids.iter().enumerate() {
                let idx = i as i32;
                SafeArrayPutElement(sa, &idx, (v as *const i32).cast())?;
            }
            Ok(sa)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        self.item(|m, it| screen_rect(m, it.1))
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        root_fragment()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_becomes_speakable_text() {
        assert_eq!(
            plain_text("**Open tasks** (2)\n- `#2` Call Sam\n\n```\ncode\n```"),
            "Open tasks (2) #2 Call Sam code"
        );
    }
}
