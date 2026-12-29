use anyhow::{Result, bail};
use gpui::{App, PathPromptOptions, Task, Window};
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod macos;

const CHOOSE_FOLDER: &str = "Choose folder";

pub fn choose(
    window: &Window,
    cx: &App,
    options: PathPromptOptions,
    filter: Option<(&'static str, Vec<&'static str>)>,
) -> Task<Result<Option<Vec<PathBuf>>>> {
    // Headless GPUI tests supply a simulated dialog response.
    let Some((label, extensions)) = filter.as_ref().filter(|_| !cx.is_test()) else {
        let answer = cx.prompt_for_paths(options);
        return cx.spawn(async move |_| validate(answer.await.unwrap_or(Ok(None))?, filter));
    };
    let dialog = rfd::AsyncFileDialog::new().set_parent(window).set_title(options.prompt.as_deref().unwrap_or("Open"));
    #[cfg(target_os = "linux")]
    let dialog = dialog.add_filter(*label, &portal_patterns(extensions));
    #[cfg(not(target_os = "linux"))]
    let dialog = dialog.add_filter(*label, extensions);

    let multiple = options.multiple;
    cx.spawn(async move |_| {
        let files = if multiple { dialog.pick_files().await } else { dialog.pick_file().await.map(|file| vec![file]) };
        validate(files.map(|files| files.into_iter().map(Into::into).collect()), filter)
    })
}

pub fn save(_window: &Window, cx: &App, directory: &Path, suggested_name: &str) -> Task<Result<Option<PathBuf>>> {
    // GPUI's macOS save panel opens without an owner. Attach it as a sheet
    // so a click in the editor cannot put the save panel behind the window.
    #[cfg(target_os = "macos")]
    if !cx.is_test() {
        let dialog = rfd::AsyncFileDialog::new().set_parent(_window).set_directory(directory).set_file_name(suggested_name);
        return cx.spawn(async move |_| Ok(dialog.save_file().await.map(Into::into)));
    }

    let answer = cx.prompt_for_new_path(directory, Some(suggested_name));
    cx.spawn(async move |_| answer.await?)
}

pub fn confirm_replace(window: &mut Window, cx: &mut App, path: &Path) -> Task<bool> {
    let answer = window.prompt(
        gpui::PromptLevel::Warning,
        &format!("Replace {}?", path.file_name().unwrap_or_default().to_string_lossy()),
        Some(&path.to_string_lossy()),
        &[gpui::PromptButton::Cancel("Cancel".into()), gpui::PromptButton::Ok("Replace".into())],
        cx,
    );
    cx.spawn(async move |_| {
        // GPUI forwards the NSAlert response code on macOS.
        answer.await.is_ok_and(|choice| choice == 1 || (cfg!(target_os = "macos") && choice == 1001))
    })
}

pub fn choose_folder(_window: &Window, cx: &App, _directory: &Path) -> Task<Result<Option<PathBuf>>> {
    #[cfg(target_os = "macos")]
    if !cx.is_test() {
        let answer = macos::choose_folder(_window, _directory);
        return cx.spawn(async move |_| Ok(answer?.recv().await.unwrap_or(None)));
    }

    let answer = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(CHOOSE_FOLDER.into()) });
    cx.spawn(async move |_| Ok(answer.await.unwrap_or(Ok(None))?.and_then(|paths| paths.into_iter().next())))
}

pub fn validate(paths: Option<Vec<PathBuf>>, filter: Option<(&str, Vec<&str>)>) -> Result<Option<Vec<PathBuf>>> {
    if let (Some(paths), Some((label, extensions))) = (&paths, filter)
        && let Some(path) =
            paths.iter().find(|path| !path.extension().is_some_and(|ext| extensions.iter().any(|candidate| ext.eq_ignore_ascii_case(candidate))))
    {
        bail!(
            "{} has an unsupported file type. Choose a file that matches the {label} filter.",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    Ok(paths)
}

#[cfg(any(target_os = "linux", test))]
fn portal_patterns(extensions: &[&str]) -> Vec<String> {
    // XDG portal globs are case-sensitive. rfd prepends `*.` to each pattern.
    extensions
        .iter()
        .map(|ext| {
            let mut pattern = String::new();
            for ch in ext.chars() {
                if ch.is_ascii_lowercase() {
                    pattern.extend(['[', ch, ch.to_ascii_uppercase(), ']']);
                } else {
                    pattern.push(ch);
                }
            }
            pattern
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_patterns_match_mixed_case_extensions() {
        assert_eq!(portal_patterns(&["png", "j2k"]), ["[pP][nN][gG]", "[jJ]2[kK]"]);
    }
}
