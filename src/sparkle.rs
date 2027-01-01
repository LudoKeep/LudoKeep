//! Main-thread bridge for the distribution bundle only.
use super::*;

unsafe extern "C" {
    fn lk_start();
    fn lk_pending() -> bool;
    fn lk_resume();
    fn lk_available() -> bool;
    fn lk_can_check() -> bool;
    fn lk_check();
    fn lk_automatic() -> bool;
    fn lk_set_automatic(value: bool);
}

impl App {
    pub(super) fn sparkle_frame(&mut self, ctx: &Context) -> bool {
        // SAFETY: App::update and the Settings view run on AppKit's main thread.
        unsafe {
            static START: std::sync::Once = std::sync::Once::new();
            START.call_once(|| lk_start());
            if !lk_pending() {
                return false;
            }
            if self.update_busy() {
                ctx.request_repaint_after(Duration::from_secs(1));
                return false;
            }
            self.closing_for_update = true;
            lk_resume();
            true
        }
    }
}

pub(super) fn settings(ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.label(concat!("LudoKeep ", env!("CARGO_PKG_VERSION")));
        // SAFETY: synchronous UI callbacks on the main thread.
        unsafe {
            if !lk_available() {
                ui.label("Updater unavailable");
                return;
            }
            if ui.add_enabled(lk_can_check(), Button::new("Check for Updates…")).clicked() {
                lk_check();
            }
            let mut automatic = lk_automatic();
            if ui.checkbox(&mut automatic, "Automatically check for updates").changed() {
                lk_set_automatic(automatic);
            }
            if lk_pending() {
                ui.label("Update waiting for LudoKeep to become idle.");
            }
        }
    });
}
