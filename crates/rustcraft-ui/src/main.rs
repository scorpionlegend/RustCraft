//! RustCraft desktop IDE entry point.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

mod chat;
mod controller;
mod documents;
mod tree_view;
mod updates;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let ui = App::new()?;
    controller::AppController::new(ui.as_weak(), runtime.handle().clone());
    ui.run()?;
    runtime.shutdown_timeout(std::time::Duration::from_millis(500));
    Ok(())
}
