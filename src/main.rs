//! Desktop entry point shared by the Skaf editors.
#![forbid(unsafe_code)]

use gpui::{Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};
use skaf_pdf_engine::build_info::APP_NAME;
use std::path::PathBuf;

fn main() {
    #[cfg(all(debug_assertions, feature = "hot-reload"))]
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("gpui::hot_reload=info"),
    )
    .init();

    skaf_pdf_engine::sign::init_crypto();
    let paths = std::env::args_os()
        .skip(1)
        .filter(|arg| !arg.to_string_lossy().starts_with("-psn_"))
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let app = gpui_platform::application().with_assets(skaf_ui::SolarIcons);
    let (send, receive) = async_channel::unbounded::<Vec<PathBuf>>();
    app.on_open_urls(move |urls| {
        let paths = urls
            .iter()
            .filter_map(|raw| url::Url::parse(raw).ok()?.to_file_path().ok())
            .collect::<Vec<_>>();
        if !paths.is_empty() {
            let _ = send.try_send(paths);
        }
    });
    app.run(move |cx| {
        skaf_ui::init(cx);
        let bounds = Bounds::centered(None, size(px(1300.), px(848.)), cx);
        let window = skaf_pdf::open_window(
            cx,
            paths,
            receive,
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(320.), px(320.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(APP_NAME.into()),
                    appears_transparent: cfg!(target_os = "macos"),
                    traffic_light_position: Some(point(px(16.), px(10.))),
                }),
                ..Default::default()
            },
        );
        cx.spawn(async move |cx| match window.await {
            Ok(_) => cx.update(|cx| cx.activate(true)),
            Err(err) => {
                eprintln!("Could not open {APP_NAME}. {err}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
    });
}
