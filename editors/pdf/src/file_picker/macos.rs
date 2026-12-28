use super::CHOOSE_FOLDER;
use anyhow::{Context as _, Result, anyhow, bail};
use async_channel::Receiver;
use block2::RcBlock;
use gpui::Window;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSModalResponse, NSModalResponseOK, NSOpenPanel, NSView};
use objc2_foundation::{NSString, NSURL};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
};

pub(super) fn choose_folder(
    window: &Window,
    directory: &Path,
) -> Result<Receiver<Option<PathBuf>>> {
    let main_thread =
        MainThreadMarker::new().context("Open the folder picker on the main thread.")?;
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|_| anyhow!("Couldn’t find the window for the folder picker."))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        bail!("Couldn’t find the window for the folder picker.");
    };
    let view_address = handle.ns_view.as_ptr().cast_const();
    let is_editor_view =
        |view: &Retained<NSView>| Retained::as_ptr(view).cast::<c_void>() == view_address;
    // GPUI installs its native view directly in the window's content view.
    let owner = NSApplication::sharedApplication(main_thread)
        .windows()
        .iter()
        .find(|window| {
            window.contentView().is_some_and(|content| {
                is_editor_view(&content)
                    || content.subviews().iter().any(|view| is_editor_view(&view))
            })
        })
        .context("Couldn’t find the window for the folder picker.")?;

    let panel = NSOpenPanel::openPanel(main_thread);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(true);
    panel.setDirectoryURL(NSURL::from_directory_path(directory).as_deref());
    panel.setPrompt(Some(&NSString::from_str(CHOOSE_FOLDER)));

    let (answer, chosen) = async_channel::bounded(1);
    let completion = RcBlock::new({
        let panel = panel.clone();
        move |response: NSModalResponse| {
            let folder = (response == NSModalResponseOK)
                .then(|| panel.URL().and_then(|url| url.to_file_path()))
                .flatten();
            let _ = answer.try_send(folder);
        }
    });
    // AppKit copies the completion block and calls it when the sheet closes.
    panel.beginSheetModalForWindow_completionHandler(&owner, &completion);
    Ok(chosen)
}
