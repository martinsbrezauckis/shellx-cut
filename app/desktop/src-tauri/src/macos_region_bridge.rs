//! AppKit foreground picker. Native identities never enter browser input.

#[cfg(target_os = "macos")]
use serde::Serialize;

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Serialize)]
pub(crate) struct WireRegionSelection {
    display_id: u32,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    parent_width: u32,
    parent_height: u32,
}

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
struct NativePickerSelection {
    display_id: u32,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    parent_width: u32,
    parent_height: u32,
}

#[cfg(target_os = "macos")]
extern "C" {
    fn sxc_macos_region_picker_is_main_thread() -> i32;
    fn sxc_macos_region_picker_present(selection: *mut NativePickerSelection) -> i32;
}

#[cfg(target_os = "macos")]
const PICKED: i32 = 0;
#[cfg(target_os = "macos")]
const CANCELLED: i32 = 1;
#[cfg(target_os = "macos")]
const REFUSED: i32 = 2;

#[cfg(target_os = "macos")]
struct AppKitMainThreadOwner(std::marker::PhantomData<std::rc::Rc<()>>);

#[cfg(target_os = "macos")]
impl AppKitMainThreadOwner {
    fn current() -> Result<Self, String> {
        // SAFETY: this queries only whether the current callback is on AppKit's
        // main thread. The non-Send proof remains inside that callback.
        (unsafe { sxc_macos_region_picker_is_main_thread() } != 0)
            .then_some(Self(std::marker::PhantomData))
            .ok_or_else(|| "the Region picker requires the AppKit main thread".to_string())
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn choose_region_on_foreground_main_thread(
    app: &tauri::AppHandle,
) -> Result<Option<WireRegionSelection>, String> {
    use tauri::Manager;

    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "the foreground ShellX Cut window is unavailable".to_string())?;
    if !window.is_focused().unwrap_or(false) {
        return Err(
            "Region selection is allowed only from the foreground ShellX Cut window".to_string(),
        );
    }
    let _owner = AppKitMainThreadOwner::current()?;
    let mut selection = NativePickerSelection {
        display_id: 0,
        left: 0,
        top: 0,
        width: 0,
        height: 0,
        parent_width: 0,
        parent_height: 0,
    };
    // SAFETY: the AppKit-main-thread proof above and the native bridge's own
    // check guarantee that the synchronous modal panel stays foreground-owned.
    match unsafe { sxc_macos_region_picker_present(&mut selection) } {
        PICKED => valid_native_selection(selection).map(Some),
        CANCELLED => Ok(None),
        REFUSED => Err("the Region selection lost foreground focus and was refused".to_string()),
        _ => Err("the native Region picker did not finish successfully".to_string()),
    }
}

#[cfg(target_os = "macos")]
fn valid_native_selection(selection: NativePickerSelection) -> Result<WireRegionSelection, String> {
    let right = selection.left.checked_add(selection.width);
    let bottom = selection.top.checked_add(selection.height);
    let valid = selection.display_id != 0
        && selection.parent_width > 0
        && selection.parent_height > 0
        && selection.left.is_multiple_of(2)
        && selection.top.is_multiple_of(2)
        && selection.width >= 32
        && selection.height >= 32
        && selection.width.is_multiple_of(2)
        && selection.height.is_multiple_of(2)
        && right.is_some_and(|right| right <= selection.parent_width)
        && bottom.is_some_and(|bottom| bottom <= selection.parent_height);
    valid
        .then_some(WireRegionSelection {
            display_id: selection.display_id,
            left: selection.left,
            top: selection.top,
            width: selection.width,
            height: selection.height,
            parent_width: selection.parent_width,
            parent_height: selection.parent_height,
        })
        .ok_or_else(|| "the native Region picker returned an invalid physical crop".to_string())
}
