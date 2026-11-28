pub mod app;
pub mod buffer;
pub mod commands;
pub mod daisyui_themes;
pub mod draft;
pub mod highlight;
pub mod input;
pub mod state;
pub mod theme;
pub mod ui;
pub mod util;
pub mod view;

pub fn run() -> anyhow::Result<()> {
    app::run()
}
