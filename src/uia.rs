//! UI Automation: a numbered snapshot of a window's controls, and pattern actions on them.
//! Patterns act inside the app (no mouse, no keyboard, no focus change). `SetFocus` is never used:
//! it would bring the window to the front.
use crate::geom::Rect;
use crate::winlist::{frame_rect, hwnd};
use anyhow::{Context, Result};
use serde::Serialize;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::*;
use windows::core::Interface;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct UiNode {
    pub id: u32,
    pub depth: u32,
    pub kind: String,
    pub name: String,
    pub value: Option<String>,
    /// In frame pixels of the seat (same as `frame` / `click`).
    pub rect: Rect,
    pub actions: Vec<&'static str>,
    pub enabled: bool,
}

/// UIA objects created in the multithreaded apartment are free-threaded; windows-rs just does not
/// mark them `Send`. Every thread that touches them joins the MTA first (`com()`).
struct Handle {
    el: IUIAutomationElement,
    native: isize,
}
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

pub struct UiSnapshot {
    pub nodes: Vec<UiNode>,
    pub truncated: bool,
    handles: Vec<Handle>,
}

impl UiSnapshot {
    /// The native window of element `id`, when it has one of its own.
    pub fn native_hwnd(&self, id: u32) -> Option<isize> {
        let h = self.handles.get((id as usize).checked_sub(1)?)?;
        (h.native != 0).then_some(h.native)
    }
}

fn com() {
    thread_local!(static INIT: () = unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); });
    INIT.with(|_| {});
}

fn automation() -> Result<IUIAutomation> {
    com();
    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.context("UI Automation indisponível")
}

fn kind_name(id: i32) -> &'static str {
    const NAMES: [&str; 41] = [
        "Button", "Calendar", "CheckBox", "ComboBox", "Edit", "Hyperlink", "Image", "ListItem", "List", "Menu",
        "MenuBar", "MenuItem", "ProgressBar", "RadioButton", "ScrollBar", "Slider", "Spinner", "StatusBar", "Tab",
        "TabItem", "Text", "ToolBar", "ToolTip", "Tree", "TreeItem", "Custom", "Group", "Thumb", "DataGrid",
        "DataItem", "Document", "SplitButton", "Window", "Pane", "Header", "HeaderItem", "Table", "TitleBar",
        "Separator", "SemanticZoom", "AppBar",
    ];
    NAMES.get((id - 50000) as usize).copied().unwrap_or("Other")
}

fn has(el: &IUIAutomationElement, pattern: UIA_PATTERN_ID) -> bool {
    unsafe { el.GetCurrentPattern(pattern) }.is_ok()
}

fn actions_of(el: &IUIAutomationElement) -> (Vec<&'static str>, Option<String>) {
    let mut a = Vec::new();
    let mut value = None;
    if has(el, UIA_InvokePatternId) {
        a.push("invoke");
    }
    if let Ok(v) = unsafe { el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) } {
        value = unsafe { v.CurrentValue() }.ok().and_then(|b| String::try_from(b).ok());
        if !unsafe { v.CurrentIsReadOnly() }.map(|b| b.as_bool()).unwrap_or(true) {
            a.push("set_value");
        }
    }
    if has(el, UIA_TogglePatternId) {
        a.push("toggle");
    }
    if has(el, UIA_ExpandCollapsePatternId) {
        a.extend(["expand", "collapse"]);
    }
    if has(el, UIA_SelectionItemPatternId) {
        a.push("select");
    }
    if has(el, UIA_ScrollPatternId) {
        a.extend(["scroll_up", "scroll_down"]);
    }
    (a, value)
}

/// Walk the control view of `top`'s tree (children of the window, depth first), at most
/// `max_nodes` elements and `max_depth` levels; off-screen subtrees are skipped.
pub fn snapshot(top: isize, max_nodes: usize, max_depth: u32) -> Result<UiSnapshot> {
    let uia = automation()?;
    // a busy app (or several clients at once) can fail the first call with E_FAIL: retry for up to 1 s
    let mut tries = 0;
    let root = loop {
        match unsafe { uia.ElementFromHandle(hwnd(top)) } {
            Ok(r) => break r,
            Err(_) if tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e).context("janela sem acessibilidade"),
        }
    };
    let walker = unsafe { uia.ControlViewWalker() }?;
    let origin = frame_rect(hwnd(top));
    let mut snap = UiSnapshot { nodes: Vec::new(), truncated: false, handles: Vec::new() };
    // explicit stack of (element, depth), children pushed in reverse to keep document order
    let mut stack: Vec<(IUIAutomationElement, u32)> = Vec::new();
    let push_children = |stack: &mut Vec<(IUIAutomationElement, u32)>, parent: &IUIAutomationElement, depth: u32| {
        let mut kids = Vec::new();
        let mut cur = unsafe { walker.GetFirstChildElement(parent) }.ok();
        while let Some(c) = cur {
            cur = unsafe { walker.GetNextSiblingElement(&c) }.ok();
            kids.push(c);
        }
        for k in kids.into_iter().rev() {
            stack.push((k, depth));
        }
    };
    push_children(&mut stack, &root, 0);
    while let Some((el, depth)) = stack.pop() {
        if unsafe { el.CurrentIsOffscreen() }.map(|b| b.as_bool()).unwrap_or(false) {
            continue;
        }
        if snap.nodes.len() >= max_nodes {
            snap.truncated = true;
            break;
        }
        let r = unsafe { el.CurrentBoundingRectangle() }.unwrap_or_default();
        let (actions, value) = actions_of(&el);
        let id = snap.nodes.len() as u32 + 1;
        snap.nodes.push(UiNode {
            id,
            depth,
            kind: kind_name(unsafe { el.CurrentControlType() }.map(|t| t.0).unwrap_or(0)).to_string(),
            name: unsafe { el.CurrentName() }.ok().and_then(|b| String::try_from(b).ok()).unwrap_or_default(),
            value,
            rect: Rect { x: r.left - origin.x, y: r.top - origin.y, w: r.right - r.left, h: r.bottom - r.top },
            actions,
            enabled: unsafe { el.CurrentIsEnabled() }.map(|b| b.as_bool()).unwrap_or(false),
        });
        let native = unsafe { el.CurrentNativeWindowHandle() }.map(|h| h.0 as isize).unwrap_or(0);
        if depth + 1 < max_depth {
            push_children(&mut stack, &el, depth + 1);
        }
        snap.handles.push(Handle { el, native });
    }
    Ok(snap)
}

/// Run `action` on element `id` of the snapshot.
pub fn act(snap: &UiSnapshot, id: u32, action: &str, value: Option<&str>) -> Result<String, String> {
    com();
    let h = (id as usize).checked_sub(1).and_then(|i| snap.handles.get(i)).ok_or(format!("elemento {id} não existe"))?;
    let el = &h.el;
    // a gone control answers ElementNotAvailable to any property read
    if unsafe { el.CurrentControlType() }.is_err() || (h.native != 0 && !crate::winlist::is_window(h.native)) {
        return Err(format!("elemento {id} não existe mais; chame ui_tree de novo"));
    }
    let refuse = || format!("elemento {id} não aceita {action}");
    fn pat<T: Interface>(el: &IUIAutomationElement, p: UIA_PATTERN_ID) -> Option<T> {
        unsafe { el.GetCurrentPatternAs::<T>(p) }.ok()
    }
    let res = unsafe {
        match action {
            "invoke" => pat::<IUIAutomationInvokePattern>(el, UIA_InvokePatternId).ok_or_else(refuse)?.Invoke(),
            "set_value" => {
                let v = value.ok_or("informe `value` para set_value")?;
                pat::<IUIAutomationValuePattern>(el, UIA_ValuePatternId).ok_or_else(refuse)?.SetValue(&windows::core::BSTR::from(v))
            }
            "toggle" => pat::<IUIAutomationTogglePattern>(el, UIA_TogglePatternId).ok_or_else(refuse)?.Toggle(),
            "expand" => pat::<IUIAutomationExpandCollapsePattern>(el, UIA_ExpandCollapsePatternId).ok_or_else(refuse)?.Expand(),
            "collapse" => pat::<IUIAutomationExpandCollapsePattern>(el, UIA_ExpandCollapsePatternId).ok_or_else(refuse)?.Collapse(),
            "select" => pat::<IUIAutomationSelectionItemPattern>(el, UIA_SelectionItemPatternId).ok_or_else(refuse)?.Select(),
            "scroll_up" | "scroll_down" => {
                let amount = if action == "scroll_up" { ScrollAmount_LargeDecrement } else { ScrollAmount_LargeIncrement };
                pat::<IUIAutomationScrollPattern>(el, UIA_ScrollPatternId).ok_or_else(refuse)?.Scroll(ScrollAmount_NoAmount, amount)
            }
            _ => return Err(format!("ação desconhecida: {action} (invoke, set_value, toggle, expand, collapse, select, scroll_up, scroll_down)")),
        }
    };
    res.map(|_| format!("{action} em [{id}] feito")).map_err(|e| format!("{action} em [{id}] falhou: {}", e.message()))
}

/// Quote a name or value on one line: newlines and tabs escaped, at most 200 characters.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for (i, c) in s.chars().enumerate() {
        if i == 200 {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One line per node, indented by depth: `[3] Button "Aperte" (20,52 120x30) invoke`.
/// Names and values are escaped (newline as `\n`, quote as `\"`) and cut at 200 characters.
pub fn render(nodes: &[UiNode]) -> String {
    let mut out = String::new();
    for n in nodes {
        out.push_str(&"  ".repeat(n.depth as usize));
        out.push_str(&format!("[{}] {} {}", n.id, n.kind, quoted(&n.name)));
        if let Some(v) = &n.value {
            out.push_str(&format!(" = {}", quoted(v)));
        }
        out.push_str(&format!(" ({},{} {}x{})", n.rect.x, n.rect.y, n.rect.w, n.rect.h));
        if !n.actions.is_empty() {
            out.push(' ');
            out.push_str(&n.actions.join(" "));
        }
        if !n.enabled {
            out.push_str(" [desativado]");
        }
        out.push('\n');
    }
    out
}
