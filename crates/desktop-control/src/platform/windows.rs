use anyhow::{Context, Result, anyhow};
use input_control::{InputController, MouseButton, MousePosition, SendInputController};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker,
    UIA_AppBarControlTypeId, UIA_ButtonControlTypeId, UIA_CONTROLTYPE_ID,
    UIA_CalendarControlTypeId, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId,
    UIA_CustomControlTypeId, UIA_DataGridControlTypeId, UIA_DataItemControlTypeId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_GroupControlTypeId,
    UIA_HeaderControlTypeId, UIA_HeaderItemControlTypeId, UIA_HyperlinkControlTypeId,
    UIA_ImageControlTypeId, UIA_ListControlTypeId, UIA_ListItemControlTypeId,
    UIA_MenuBarControlTypeId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId,
    UIA_PaneControlTypeId, UIA_ProgressBarControlTypeId, UIA_RadioButtonControlTypeId,
    UIA_ScrollBarControlTypeId, UIA_SemanticZoomControlTypeId, UIA_SeparatorControlTypeId,
    UIA_SliderControlTypeId, UIA_SpinnerControlTypeId, UIA_SplitButtonControlTypeId,
    UIA_StatusBarControlTypeId, UIA_TabControlTypeId, UIA_TabItemControlTypeId,
    UIA_TableControlTypeId, UIA_TextControlTypeId, UIA_ThumbControlTypeId,
    UIA_TitleBarControlTypeId, UIA_ToolBarControlTypeId, UIA_ToolTipControlTypeId,
    UIA_TreeControlTypeId, UIA_TreeItemControlTypeId, UIA_WindowControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::BOOL;

use crate::{ActionResult, ControlNode, Point, Rect, TreeOptions, WindowId, WindowInfo};

pub fn list_windows() -> Result<Vec<WindowInfo>> {
    unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let windows = unsafe { &mut *(lparam.0 as *mut Vec<WindowInfo>) };
        if let Ok(info) = window_info(hwnd) {
            if !info.title.is_empty() || info.visible {
                windows.push(info);
            }
        }
        true.into()
    }

    let mut windows = Vec::new();
    unsafe {
        EnumWindows(
            Some(enum_window),
            LPARAM((&mut windows as *mut Vec<WindowInfo>) as isize),
        )
        .context("failed to enumerate desktop windows")?;
    }
    Ok(windows)
}

pub fn foreground_window() -> Result<Option<WindowInfo>> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return Ok(None);
    }
    Ok(Some(window_info(hwnd)?))
}

pub fn control_tree(window_id: WindowId, options: TreeOptions) -> Result<ControlNode> {
    let automation = automation()?;
    let hwnd = hwnd_from_id(window_id);
    let root = unsafe { automation.ElementFromHandle(hwnd) }.with_context(|| {
        format!(
            "failed to get UI Automation element for window {:?}",
            window_id
        )
    })?;
    let walker = unsafe { automation.ControlViewWalker() }
        .context("failed to create UI Automation control view walker")?;
    let mut remaining = options.max_nodes.max(1);
    element_tree(
        &walker,
        &root,
        "0".to_string(),
        0,
        options.max_depth,
        &mut remaining,
    )
}

pub fn control_at_point(point: Point) -> Result<ControlNode> {
    let automation = automation()?;
    let element = unsafe {
        automation.ElementFromPoint(POINT {
            x: point.x,
            y: point.y,
        })
    }
    .with_context(|| {
        format!(
            "failed to get UI Automation element at {},{}",
            point.x, point.y
        )
    })?;
    element_node(&element, "point".to_string(), Vec::new())
}

pub fn focus_control_at_point(point: Point) -> Result<ActionResult> {
    let automation = automation()?;
    let element = unsafe {
        automation.ElementFromPoint(POINT {
            x: point.x,
            y: point.y,
        })
    }
    .with_context(|| {
        format!(
            "failed to get UI Automation element at {},{}",
            point.x, point.y
        )
    })?;
    unsafe { element.SetFocus() }.with_context(|| {
        format!(
            "failed to focus UI Automation element at {},{}",
            point.x, point.y
        )
    })?;
    Ok(ActionResult::ok("focused control at point"))
}

pub fn click_point(point: Point) -> Result<ActionResult> {
    let input = SendInputController::new();
    input
        .move_mouse(MousePosition::Absolute {
            x: point.x,
            y: point.y,
        })
        .map_err(|error| anyhow!(error))
        .with_context(|| format!("failed to move mouse to {},{}", point.x, point.y))?;
    input
        .click(MouseButton::Left)
        .map_err(|error| anyhow!(error))
        .context("failed to click left mouse button")?;
    Ok(ActionResult::ok("clicked point"))
}

fn automation() -> Result<IUIAutomation> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .context("failed to create UI Automation client")
    }
}

fn element_tree(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    id: String,
    depth: usize,
    max_depth: usize,
    remaining: &mut usize,
) -> Result<ControlNode> {
    if *remaining == 0 {
        return Ok(element_node(element, id, Vec::new())?);
    }
    *remaining -= 1;

    let mut children = Vec::new();
    if depth < max_depth && *remaining > 0 {
        let mut child_index = 0usize;
        let mut child = unsafe { walker.GetFirstChildElement(element) }.ok();
        while let Some(current) = child {
            if *remaining == 0 {
                break;
            }
            let child_id = format!("{id}/{child_index}");
            children.push(element_tree(
                walker,
                &current,
                child_id,
                depth + 1,
                max_depth,
                remaining,
            )?);
            child = unsafe { walker.GetNextSiblingElement(&current) }.ok();
            child_index += 1;
        }
    }

    element_node(element, id, children)
}

fn element_node(
    element: &IUIAutomationElement,
    id: String,
    children: Vec<ControlNode>,
) -> Result<ControlNode> {
    let control_type = unsafe { element.CurrentControlType() }
        .context("failed to query UI Automation control type")?;
    let name = unsafe { element.CurrentName() }
        .map(bstr_to_string)
        .unwrap_or_default();
    let automation_id = unsafe { element.CurrentAutomationId() }
        .map(bstr_to_string)
        .unwrap_or_default();
    let bounds = unsafe { element.CurrentBoundingRectangle() }
        .ok()
        .and_then(rect_from_win32);
    let enabled = unsafe { element.CurrentIsEnabled() }
        .ok()
        .map(bool_from_win32);
    let keyboard_focusable = unsafe { element.CurrentIsKeyboardFocusable() }
        .ok()
        .map(bool_from_win32);

    Ok(ControlNode {
        id,
        role: control_type_name(control_type).to_string(),
        control_type: control_type.0,
        name,
        automation_id,
        bounds,
        enabled,
        keyboard_focusable,
        children,
    })
}

fn window_info(hwnd: HWND) -> Result<WindowInfo> {
    let mut process_id = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut process_id));
    }
    let foreground = unsafe { GetForegroundWindow() } == hwnd;
    Ok(WindowInfo {
        id: WindowId(hwnd.0 as isize),
        title: window_text(hwnd),
        class_name: window_class_name(hwnd),
        process_id,
        bounds: window_rect(hwnd).ok().flatten(),
        visible: unsafe { IsWindowVisible(hwnd).as_bool() },
        foreground,
    })
}

fn window_text(hwnd: HWND) -> String {
    let mut buffer = vec![0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buffer = vec![0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn window_rect(hwnd: HWND) -> Result<Option<Rect>> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.context("failed to query window bounds")?;
    Ok(rect_from_win32(rect))
}

fn rect_from_win32(rect: RECT) -> Option<Rect> {
    let value = Rect {
        left: rect.left,
        top: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    };
    (!value.is_empty()).then_some(value)
}

fn hwnd_from_id(id: WindowId) -> HWND {
    HWND(id.0 as *mut core::ffi::c_void)
}

fn bstr_to_string(value: windows::core::BSTR) -> String {
    value.to_string()
}

fn bool_from_win32(value: windows::core::BOOL) -> bool {
    value.as_bool()
}

#[allow(non_upper_case_globals)]
fn control_type_name(control_type: UIA_CONTROLTYPE_ID) -> &'static str {
    match control_type {
        UIA_ButtonControlTypeId => "button",
        UIA_CalendarControlTypeId => "calendar",
        UIA_CheckBoxControlTypeId => "checkbox",
        UIA_ComboBoxControlTypeId => "combobox",
        UIA_EditControlTypeId => "edit",
        UIA_HyperlinkControlTypeId => "hyperlink",
        UIA_ImageControlTypeId => "image",
        UIA_ListItemControlTypeId => "list_item",
        UIA_ListControlTypeId => "list",
        UIA_MenuControlTypeId => "menu",
        UIA_MenuBarControlTypeId => "menu_bar",
        UIA_MenuItemControlTypeId => "menu_item",
        UIA_ProgressBarControlTypeId => "progress_bar",
        UIA_RadioButtonControlTypeId => "radio_button",
        UIA_ScrollBarControlTypeId => "scrollbar",
        UIA_SliderControlTypeId => "slider",
        UIA_SpinnerControlTypeId => "spinner",
        UIA_StatusBarControlTypeId => "status_bar",
        UIA_TabControlTypeId => "tab",
        UIA_TabItemControlTypeId => "tab_item",
        UIA_TextControlTypeId => "text",
        UIA_ToolBarControlTypeId => "toolbar",
        UIA_ToolTipControlTypeId => "tooltip",
        UIA_TreeControlTypeId => "tree",
        UIA_TreeItemControlTypeId => "tree_item",
        UIA_CustomControlTypeId => "custom",
        UIA_GroupControlTypeId => "group",
        UIA_ThumbControlTypeId => "thumb",
        UIA_DataGridControlTypeId => "data_grid",
        UIA_DataItemControlTypeId => "data_item",
        UIA_DocumentControlTypeId => "document",
        UIA_SplitButtonControlTypeId => "split_button",
        UIA_WindowControlTypeId => "window",
        UIA_PaneControlTypeId => "pane",
        UIA_HeaderControlTypeId => "header",
        UIA_HeaderItemControlTypeId => "header_item",
        UIA_TableControlTypeId => "table",
        UIA_TitleBarControlTypeId => "title_bar",
        UIA_SeparatorControlTypeId => "separator",
        UIA_SemanticZoomControlTypeId => "semantic_zoom",
        UIA_AppBarControlTypeId => "app_bar",
        _ => "unknown",
    }
}
