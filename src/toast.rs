use super::*;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Toast {
    pub(super) started: Option<Instant>,
    shown: String,
    since: Option<Instant>,
}

impl App {
    pub(super) fn show_toast(&mut self, ctx: &Context) {
        let activity = self.background_activity();
        let foreground = self.pending.is_some();
        if self.tab == 5 && foreground {
            return;
        }
        let pending = foreground || (activity.is_some() && self.tab != 5 && self.notice.is_empty());
        let started = if foreground {
            self.toast.started
        } else {
            self.transfer_started()
        };
        if pending && started.is_some_and(|s| s.elapsed() < Duration::from_millis(400)) {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if self.toast.shown != self.notice {
            self.toast.shown = self.notice.clone();
            self.toast.since = Some(Instant::now());
        }
        if !pending && self.notice.is_empty() {
            return;
        }
        let transient = !pending
            && [
                "Restored ",
                "Local copy removed.",
                "Moved local game",
                "Cloud copy verified",
                "Store installation removed.",
            ]
            .iter()
            .any(|s| self.notice.starts_with(s));
        if transient {
            if self
                .toast
                .since
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(5))
            {
                self.notice.clear();
                self.toast.shown.clear();
                return;
            }
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        let (title, stats) = if let Some((title, stats)) = activity.filter(|_| !foreground) {
            (title, Some(stats))
        } else {
            (self.busy.clone(), self.transfers.dash.active_stats())
        };
        let mut dismiss = false;
        let area = Area::new(Id::new("task-toast"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-22., -22.))
            .order(Order::Foreground)
            .movable(false)
            .default_width(356.)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(PANEL)
                    .stroke(Stroke::new(1_f32, cinema::BORDER))
                    .corner_radius(13)
                    .inner_margin(15)
                    .show(ui, |ui| {
                        ui.set_width(326.);
                        ui.horizontal_top(|ui| {
                            if pending {
                                ui.add(Spinner::new().size(19.).color(LIME));
                            }
                            ui.vertical(|ui| {
                                ui.set_width(292.);
                                if pending {
                                    let phase = stats.as_ref().map(|s| s.phase).unwrap_or_default();
                                    ui.add(
                                        Label::new(RichText::new(&title).strong().color(INK))
                                            .truncate(),
                                    );
                                    if !phase.is_empty() && phase != title {
                                        ui.label(RichText::new(phase).color(MUTED).size(13.));
                                    }
                                    if let Some(s) = &stats
                                        && s.total > 0
                                    {
                                        ui.add_space(5.);
                                        ui.add(
                                            ProgressBar::new(
                                                (s.done as f32 / s.total as f32).min(1.),
                                            )
                                            .fill(LIME)
                                            .desired_height(5.),
                                        );
                                    }
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("View transfers  ›")
                                                .color(LIME)
                                                .size(13.),
                                        );
                                        if let Some(s) = &stats
                                            && s.total > 0
                                        {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{:.0}%",
                                                            100. * s.done as f32 / s.total as f32
                                                        ))
                                                        .size(13.)
                                                        .color(MUTED),
                                                    );
                                                },
                                            );
                                        }
                                    });
                                } else {
                                    ScrollArea::vertical().max_height(150.).show(ui, |ui| {
                                        ui.add(
                                            Label::new(RichText::new(&self.notice).color(INK))
                                                .wrap(),
                                        );
                                    });
                                }
                            });
                            if !pending {
                                dismiss = ui.small_button("×").on_hover_text("Dismiss").clicked();
                            }
                        });
                    });
            });
        if pending {
            let hit = area
                .response
                .clone()
                .interact(Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            if hit.clicked() {
                self.transfer_open();
            }
        }
        if dismiss {
            self.notice.clear();
            self.toast.shown.clear();
        }
        if area.response.contains_pointer() {
            self.toast.since = Some(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toast_delay_and_dismissal() {
        let ctx = Context::default();
        let t = tempfile::tempdir().unwrap();
        let mut app = App::new(&ctx, t.path().join("library.json"), Library::default());
        let (_tx, rx) = mpsc::channel();
        app.pending = Some(rx);
        app.busy = "Checking uninstall safety".into();
        app.toast.started = Some(Instant::now());
        let render = |app: &mut App| {
            let _ = ctx.run(Default::default(), |ctx| app.show_toast(ctx));
        };
        render(&mut app);
        assert!(ctx.memory(|m| m.area_rect(Id::new("task-toast"))).is_none());
        app.toast.started = Some(Instant::now() - Duration::from_secs(1));
        render(&mut app);
        assert!(ctx.memory(|m| m.area_rect(Id::new("task-toast"))).is_some());
        render(&mut app);
        let pos = ctx
            .memory(|m| m.area_rect(Id::new("task-toast")))
            .unwrap()
            .center();
        for pressed in [true, false] {
            let input = RawInput {
                events: vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.show_toast(ctx));
        }
        assert_eq!(app.tab, 5);
        app.pending = None;
        app.notice = "Cloud copy verified by full readback.".into();
        render(&mut app);
        app.toast.since = Some(Instant::now() - Duration::from_secs(6));
        render(&mut app);
        assert!(app.notice.is_empty());
        app.notice = "Missing cloud block".into();
        render(&mut app);
        app.toast.since = Some(Instant::now() - Duration::from_secs(6));
        render(&mut app);
        assert!(!app.notice.is_empty());
    }
}
