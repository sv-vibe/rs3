#![cfg_attr(windows, windows_subsystem = "windows")]
// gpui-kit's macros name the engine `gpui`.
extern crate gpui_kit as gpui;

mod app;
mod workspace;
mod diffs;
mod attachments;
#[cfg(feature = "bench")]
mod bench;
mod composer;
mod desktop;
mod highlight;
mod files;
mod forge;
mod panel;
mod keys;
mod links;
mod live;
mod machines;
mod markdown;
mod model;
mod moves;
mod notify;
mod office;
mod pairing;
mod palette;
mod preferences;
mod requests;
mod selection;
mod settings;
mod side;
mod sidebar;
mod svg;
mod terminal;
mod theme;
mod timeline;
mod titlebar;
mod window;

use gpui_kit::{
    assets::AllAssets,
    *,
};
use rs3_core::store::Store;
/// Packages carry the version of the server inside them.
const VERSION: &str = match option_env!("RS3_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

pub const APP_ID: &str = "rs3-native";

#[cfg(target_os = "linux")]
fn select_renderer() {
    use std::{env, fs, os::unix::process::CommandExt, process::Command};

    // Jammy's software Vulkan can present an entirely black window. GPUI enables
    // both backends unconditionally, so leave only EGL visible to the loader.
    if env::var_os("VK_ICD_FILENAMES").is_some() || env::var_os("VK_DRIVER_FILES").is_some() {
        return;
    }
    let software = env::var("LIBGL_ALWAYS_SOFTWARE").is_ok_and(|v| matches!(v.as_str(), "1" | "true"))
        || (!std::path::Path::new("/dev/nvidia0").exists()
            && !fs::read_dir("/dev/dri").into_iter().flatten().flatten().any(|entry| entry.file_name().as_encoded_bytes().starts_with(b"renderD")));
    let use_gl = match env::var("RS3_OPENGL").as_deref() {
        Ok(value) => value == "1",
        Err(_) => software && fs::read_to_string("/etc/os-release").is_ok_and(|os| os.lines().any(|line| line == "VERSION_CODENAME=jammy")),
    };
    if use_gl && let Ok(program) = env::current_exe() {
        let mut command = Command::new(program);
        // GLVND can choose the hardware EGL vendor even when software rendering was requested.
        let mesa = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
        if software && env::var_os("__EGL_VENDOR_LIBRARY_FILENAMES").is_none() && std::path::Path::new(mesa).exists() {
            command.env("__EGL_VENDOR_LIBRARY_FILENAMES", mesa);
        }
        let error = command.args(env::args_os().skip(1)).env("VK_ICD_FILENAMES", "/dev/null").exec();
        eprintln!("Could not restart rs3 with OpenGL: {error}");
    }
}

fn main() {
    // `ssh` starts this program again to ask for a password.
    if rs3_core::host::ssh::answer() {
        return;
    }
    #[cfg(target_os = "linux")]
    select_renderer();
    // Reads no secrets and shows no prompt.
    let store = Store::open();
    let Some((instance, links)) = desktop::claim(&store) else { return };
    let preferences = store.as_ref().ok().and_then(|store| store.preferences.load().ok()).unwrap_or_default();
    // All of them: a project's own icon can be any.
    gpui_kit::application().with_assets(AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        gpui_kit::component::Theme::sync_system_appearance(None, cx);
        app::init(cx);
        desktop::init(instance, cx);
        cx.set_app_identity(notify::APP_ID, "rs3");
        settings::apply_look(&preferences.client, cx);
        preferences::apply(preferences.clone(), cx);
        let options = WindowOptions {
            window_bounds: Some(window::bounds(&preferences, cx)),
            window_min_size: Some(size(px(360.), px(400.))),
            app_id: Some(APP_ID.into()),
            ..titlebar::options()
        };
        let build = move |window: &mut Window, cx: &mut App| {
            let shell = cx.new(|cx| app::Shell::new(model::Model::default(), Some(store), window, cx));
            #[cfg(feature = "bench")]
            bench::start(&shell, window, cx);
            desktop::register(&shell, window, cx);
            cx.defer(move |cx| desktop::open_links(links, cx));
            shell
        };
        let opening = gpui_kit::open_window(options, cx, build);
        cx.spawn(async move |cx| {
            if let Err(error) = opening.await {
                eprintln!("rs3 could not open its main window: {error:#}");
                #[cfg(target_os = "linux")]
                eprintln!("Check your display and graphics drivers. Set RS3_OPENGL=1 to try OpenGL or RS3_OPENGL=0 for automatic GPU selection.");
                cx.update(|cx| cx.quit());
            }
        }).detach();
    });

}
