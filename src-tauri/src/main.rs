#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

fn main() {
    #[cfg(debug_assertions)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|argument| argument == "--export-bindings")
    {
        let path = std::env::args_os().nth(2);
        devpulse_desktop::export_bindings(path.as_deref().map(std::path::Path::new))
            .expect("generate Devpulse TypeScript bindings");
        return;
    }

    devpulse_desktop::run().expect("start Devpulse desktop");
}
