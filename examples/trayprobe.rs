//! Tries the way the tracker's window goes into the notification area, beside the tracker in use
//! on this PC: a small window titled "Grindwatch Trayprobe" with the icon of
//! `grindwatch::win::tray`, closed and shown again the way the tracker's window is
//! (`background_ui.rs`). Every frame it writes "<logic frames> <ui frames> <shown>" to the file
//! named first, so a script can see that it goes on while hidden.
//!
//!   cargo run --example trayprobe -- <frames file>
//!
//! A close from outside ends it only with its quit event set (`shell::close_window_titled`).

#[cfg(windows)]
fn main() {
    use eframe::egui;
    use grindwatch::win::shell::{self, Window};
    use grindwatch::win::tray;

    const TITLE: &str = "Grindwatch Trayprobe";

    fn own_window() -> Option<Window> {
        use windows::core::PCWSTR;
        let (class, title) = (wide("Window Class"), wide(TITLE));
        let h = unsafe { windows::Win32::UI::WindowsAndMessaging::FindWindowW(PCWSTR(class.as_ptr()), PCWSTR(title.as_ptr())) }.ok()?;
        (!h.is_invalid()).then(|| Window(h.0 as isize))
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct Probe {
        file: std::path::PathBuf,
        logic: u64,
        ui: u64,
        raise: bool,
        quitting: bool,
    }

    impl eframe::App for Probe {
        fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            self.logic += 1;
            if self.logic == 1 {
                let c = ctx.clone();
                tray::start(move || c.request_repaint());
            }
            if tray::take_quit() {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if tray::take_show() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                self.raise = true;
                ctx.request_repaint();
            } else if std::mem::take(&mut self.raise) {
                if let Some(w) = own_window() {
                    shell::to_front(w);
                }
            }
            if ctx.input(|i| i.viewport().close_requested()) && !(self.quitting || tray::quit_asked() || !tray::shown()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            let shown = own_window().is_some_and(|w| !shell::hidden(w));
            let _ = std::fs::write(&self.file, format!("{} {} {}", self.logic, self.ui, shown as u8));
            // Like the engine's ticks.
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }

        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            self.ui += 1;
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label(format!("logic {}  ui {}", self.logic, self.ui));
            });
        }
    }

    let file = std::path::PathBuf::from(std::env::args().nth(1).expect("frames file"));
    let options = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_title(TITLE).with_inner_size([360.0, 160.0]).with_active(false), ..Default::default() };
    let r = eframe::run_native(TITLE, options, Box::new(move |_| Ok(Box::new(Probe { file, logic: 0, ui: 0, raise: false, quitting: false }))));
    tray::remove();
    println!("ended: {:?}", r.map_err(|e| e.to_string()));
}

#[cfg(not(windows))]
fn main() {
    eprintln!("only on Windows");
}
