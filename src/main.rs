#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod context_menu;
mod icon;
mod logging;
mod platform;
mod worker;

use std::path::PathBuf;

use cpui::Options;
use cpui_desktop::{Acquired, SingleInstance};

use crate::app::{PdfRepwdApp, APP_ID};

fn main() -> Result<(), cpui::Error> {
    logging::init();
    let initial: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect();
    let instance = match SingleInstance::acquire(APP_ID) {
        Ok(Acquired::Held(instance)) => Some(instance),
        Ok(Acquired::Forwarded) => {
            logging::info(format_args!("检测到已有实例，已将请求转发过去"));
            return Ok(());
        }
        Err(error) => {
            logging::warn(format_args!("单实例检测不可用，继续启动：{error}"));
            None
        }
    };
    let app = PdfRepwdApp::new(instance, initial);
    let mut options = Options::new("PDFRePWD")
        .app_id(APP_ID)
        .size(780, 620)
        .min_size(700, 560)
        .decorations(false)
        .centered();
    if let Some(icon) = icon::load_app_icon() {
        options = options.icon(icon);
    }
    cpui::run(options, app)
}
