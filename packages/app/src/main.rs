#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod build_info;
mod bundle;
mod icons;
mod instance;

use deveco_agent::discover_runtime;
use instance::{
    InstanceLockError, StaleInstanceTakeover, acquire_waiting, notify_stale_instance,
    running_instance_is_stale, take_over_stale_instance,
};
use rune::AppSpec;
use std::time::Duration;

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    if arguments.iter().any(|argument| argument == "--version") {
        match build_info::build_stamp() {
            Some(stamp) => println!("{} (build {stamp})", build_info::version_title()),
            None => println!("{}", build_info::version_title()),
        }
        return;
    }
    if arguments
        .iter()
        .any(|argument| argument == "--workspace-info")
    {
        println!("{}", app::workspace_directory().display());
        return;
    }
    if arguments.iter().any(|argument| argument == "--agent-info") {
        println!(
            "{}",
            serde_json::to_string_pretty(&discover_runtime())
                .expect("serialize agent runtime information")
        );
        return;
    }

    let restarting = std::env::var_os("RUNE_RELAUNCH_AFTER").is_some();
    let lock_wait = if restarting {
        Duration::from_secs(12)
    } else {
        Duration::ZERO
    };
    let _instance_lock = match acquire_waiting(lock_wait) {
        Ok(lock) => Some(lock),
        Err(InstanceLockError::AlreadyRunning(path)) => {
            let replaced = if restarting {
                None
            } else {
                match take_over_stale_instance(&path, Duration::from_secs(6)) {
                    StaleInstanceTakeover::Acquired(lock) => Some(lock),
                    StaleInstanceTakeover::StillRunning | StaleInstanceTakeover::NotStale => None,
                }
            };
            match replaced {
                Some(lock) => Some(lock),
                None => {
                    eprintln!(
                        "DevEco Code Desktop 已在运行（实例锁：{}）；为避免重复启动 deveco serve，本次启动已取消。",
                        path.display()
                    );
                    if !restarting && running_instance_is_stale(&path) {
                        notify_stale_instance();
                    }
                    return;
                }
            }
        }
        Err(InstanceLockError::Io(message)) => {
            eprintln!("警告：{message}；继续启动，但无法阻止重复实例。");
            None
        }
    };

    let spec = AppSpec {
        title: "DevEco Code Desktop — AI IDE",
        size: (1480.0, 900.0),
        min_size: Some((1080.0, 680.0)),
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        setup: Some(app::setup),
        poll: Some(app::poll),
        on_key: Some(app::on_key),
        ..AppSpec::new(
            "DevEco Code Desktop — AI IDE",
            (1480.0, 900.0),
            app::App::init,
            app::view,
        )
    };
    if let Err(error) = rune::set_app_icon(icons::APP_ICON_PNG.to_vec()) {
        eprintln!("警告：无法设置应用图标：{error}");
    }
    rune::App::new(spec)
        .titlebar(rune::Titlebar::new(app::TITLEBAR_HEIGHT))
        .tab_visits_controls(true)
        .in_window_popup_menus(true)
        .on_popup_menu(app::menus::on_popup_menu)
        .on_field_menu(app::menus::on_field_menu)
        .on_key_capture(app::on_key_capture)
        .on_focus(app::on_focus)
        .on_open_files(app::on_open_files)
        .on_close_request(app::on_close_request)
        .on_quit(app::on_quit)
        .run();
}
