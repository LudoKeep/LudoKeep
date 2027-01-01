use super::*;
use ludokeep::{Release, Rule};
use market::{Ready, candidates, matches};
use semver::Version;
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Panel {
    pub choices: Option<engine_picker::Choices>,
    #[cfg(not(target_os = "macos"))]
    pub browser: Option<engine_picker::Browser>,
    pub open: bool,
    pub direct_import: bool,
    pub selected: usize,
    pub more: bool,
    attempted: BTreeSet<(usize, String, String)>,
}
fn family(e: &Engine) -> &str {
    match e.mode {
        engines::Mode::Modern => "sa-modern",
        engines::Mode::External => &e.rule,
        _ => &e.rule,
    }
}
fn same_repo(a: &Release, b: &Release) -> bool {
    a.source.split_once("/releases/").map(|i| i.0) == b.source.split_once("/releases/").map(|i| i.0)
}
fn newer(a: &Release, b: &Release) -> bool {
    Version::parse(&a.version).ok() > Version::parse(&b.version).ok()
}
impl App {
    pub fn find_engine(&mut self) {
        if self.cloud.engaged() {
            self.notice = "Close the running game before changing engines.".into();
            return;
        }
        self.notice.clear();
        self.open_game(self.selected, cinema::Page::Engines);
        self.market.open = true;
        self.market.selected = self.selected;
        self.market.more = false;
    }
    pub fn market_received(&mut self, mut item: Ready) -> Result<String> {
        let i = item.game;
        if let Some(r) = &item.engine.receipt.release {
            item.engine.shared_id = r.sha256.clone();
        }
        let game = self
            .db
            .games
            .get_mut(i)
            .context("Game no longer in library")?;
        let prev = game.clone();
        game.skip_auto_engine = false;
        let platform = if cfg!(target_os = "macos") && !item.engine.receipt.mac_verified {
            " Apple verification failed. macOS may block launch."
        } else {
            ""
        };
        let info = if item.engine.receipt.pre_upgrade.is_dir() {
            " Save snapshot created."
        } else {
            ""
        };
        if let Some(j) = item.old {
            game.engines[j].receipt.auto = false
        }
        game.engines.push(item.engine);
        game.active = game.engines.len();
        if let Err(e) = self.db.save(&self.path) {
            self.db.games[i] = prev;
            return Err(e);
        }
        self.db.index_engines();
        self.enqueue_engine(i);
        self.selected = i;
        self.cloud = Default::default();
        Ok(format!(
            "Package hash verified and installed.{info}{platform}"
        ))
    }
    fn trust_market(&self) -> bool {
        self.rules.book.revision == 1
            || (!self.db.package_key.is_empty() && self.db.package_key == self.db.feed.key)
    }
    fn obtain(&mut self, i: usize, rule: Rule, r: Release, automatic: bool) {
        if !self.trust_market() {
            self.notice = "Approve this catalog key for packages first.".into();
            return;
        }
        let home = self.path.parent().unwrap().to_owned();
        let game = self.db.games[i].clone();
        let scanner = self.db.scanner.clone();
        let cached = self
            .db
            .pool
            .iter()
            .find(|e| e.receipt.release.as_ref() == Some(&r) && e.visible(false))
            .cloned();
        self.start("Checking engine package", move |_| {
            if let Some(mut engine) = cached {
                ensure!(matches(&game.data, &rule), "Game data mismatch");
                engine.receipt.scanned = market::scan(&engine.package_root, &scanner)?;
                #[cfg(target_os = "macos")]
                {
                    engine.receipt.mac_verified = market::quarantine(&engine.exe)?;
                    ensure!(
                        !automatic || engine.receipt.mac_verified,
                        "Could not verify this update"
                    );
                }
                let old = game
                    .active
                    .checked_sub(1)
                    .filter(|&j| game.engines.get(j).is_some_and(|e| family(e) == rule.id));
                if let Some(j) = old {
                    let prev = &game.engines[j];
                    engine.receipt.pre_upgrade = market::snapshot(&home, &prev.saves)?;
                    if prev.saves.group == rule.saves.group() {
                        engine.saves = prev.saves.clone();
                    }
                    engine.arguments = prev.arguments.clone();
                    engine.receipt.auto = prev.receipt.auto;
                }
                return Ok(Task::Engine(Box::new(Ready {
                    game: i,
                    old,
                    engine,
                })));
            }

            Ok(Task::Engine(Box::new(market::install(
                &home, i, &game, &r, &rule, &scanner, automatic,
            )?)))
        });
    }
    pub fn auto_engines(&mut self, ctx: &Context) {
        if self.market.open
            || self.importing()
            || self.pending.is_some()
            || self.edit.is_some()
            || self.manager.is_some()
            || self.engines_ui.folder.is_some()
            || self.cloud.engaged()
            || self.cloud.dialog.is_some()
            || !self.trust_market()
        {
            return;
        }
        for (i, g) in self.db.games.iter().enumerate() {
            let Some(e) = g
                .engines
                .get(g.active.wrapping_sub(1))
                .filter(|e| e.receipt.auto)
            else {
                continue;
            };
            let Some(old) = &e.receipt.release else {
                continue;
            };
            let Some(new) = candidates(&self.rules.book, &old.engine).into_iter().next() else {
                continue;
            };
            if !newer(new, old)
                || !same_repo(new, old)
                || g.engines
                    .iter()
                    .any(|e| e.receipt.release.as_ref() == Some(new))
            {
                continue;
            }
            let Some(rule) = self
                .rules
                .book
                .rules
                .engine
                .iter()
                .find(|r| r.id == new.engine)
            else {
                continue;
            };
            if !matches(&g.data, rule)
                || !self
                    .market
                    .attempted
                    .insert((i, new.engine.clone(), new.sha256.clone()))
            {
                continue;
            }
            self.obtain(i, rule.clone(), new.clone(), true);
            ctx.request_repaint();
            break;
        }
    }
    pub(crate) fn switch_version(&mut self, i: usize, j: usize) -> Result<()> {
        ensure!(
            self.pending.is_none() && !self.cloud.engaged(),
            "Wait until transfers and games have finished."
        );
        let g = &mut self.db.games[i];
        let old = g.clone();
        let e = &g.engines[j];
        ensure!(installed(&e.exe), "Install the missing version first.");
        if let Some(current) = g.engines.get_mut(g.active.wrapping_sub(1)) {
            current.receipt.auto = false
        }
        g.engines[j].receipt.auto = false;
        g.active = j + 1;
        if let Err(e) = self.db.save(&self.path) {
            self.db.games[i] = old;
            return Err(e);
        }
        self.enqueue_engine(i);
        self.selected = i;
        self.cloud = Default::default();
        Ok(())
    }
    pub(crate) fn close_market(&mut self) {
        self.market.open = false;
        self.market.direct_import = false;
        self.market.choices = None;
        #[cfg(not(target_os = "macos"))]
        {
            self.market.browser = None;
        }
    }
    pub(crate) fn engine_catalog(&mut self, ui: &mut Ui) {
        self.import_button(ui);
        if self.db.remote.is_empty() {
            ui.colored_label(
                MUTED,
                "Connect encrypted storage to back up imported engines.",
            );
        } else {
            ui.colored_label(
                MUTED,
                format!("Imported packages are backed up to {}.", self.db.remote),
            );
        }
        ui.add_space(12.);
        self.shared_panel(ui);
        self.market_cards(ui);
        ui.collapsing("Advanced", |ui| {
            ui.checkbox(&mut self.market.more, "Show other shared engines");
            self.compatibility_options(ui);
            self.market_filters(ui);
            self.check_options(ui);
        });
    }
    pub fn close_inactive_engine_editors(&mut self) {
        if self.market.open
            && (self.view.game != Some((self.market.selected, cinema::Page::Engines))
                || self.tab >= 4)
        {
            self.close_market();
        }
        if !matches!(self.view.game, Some((_, cinema::Page::Engines))) || self.tab >= 4 {
            self.engines_ui.folder = None;
        }
    }
    fn check_options(&mut self, ui: &mut Ui) {
        ui.collapsing("Package checks", |ui| {
            ui.label("LudoKeep checks the package size and SHA-256 before installation.");
            ui.label("A matching hash cannot establish that an engine is malware-free.");
            let old = self.db.scanner.clone();
            field(
                ui,
                "Optional trusted clamscan executable",
                &mut self.db.scanner,
                &[],
            );
            if old != self.db.scanner {
                self.save()
            }
            if self.db.scanner.as_os_str().is_empty() {
                ui.label("Antivirus scanning is off.");
            }
        });
    }
    fn market_filters(&mut self, ui: &mut Ui) {
        if self.rules.book.revision > 1 {
            ui.collapsing("Package publisher", |ui| {
                ui.label(
                    "Only approve a key whose publisher you trust to distribute executable code.",
                );
                ui.monospace(&self.db.feed.key);
                let mut allow = self.trust_market();
                if ui
                    .checkbox(&mut allow, "Trust this signing key for package installs")
                    .changed()
                {
                    self.db.package_key = if allow {
                        self.db.feed.key.clone()
                    } else {
                        String::new()
                    };
                    self.save()
                }
            });
        }
        ui.add_space(12.);
    }
    fn market_cards(&mut self, ui: &mut Ui) {
        let i = self.market.selected;
        let g = self.db.games.get(i).cloned();
        let entries: Vec<_> = self
            .rules
            .book
            .rules
            .engine
            .iter()
            .filter(|r| {
                g.as_ref().is_some_and(|g| matches(&g.data, r))
                    && !candidates(&self.rules.book, &r.id).is_empty()
            })
            .cloned()
            .collect();
        for (count, rule) in entries.into_iter().enumerate() {
            let compatible = true;
            if count == 0 {
                ui.add_space(18.);
                ui.heading("Available downloads");
            }

            ui.push_id(&rule.id, |ui| {
                cinema::section().show(ui, |ui| {
                    ui.set_width((ui.available_width() - 4.).max(300.));
                    self.market_card(ui, &rule, g.as_ref(), compatible);
                });
            });
            ui.add_space(9.);
        }
    }
    fn market_card(&mut self, ui: &mut Ui, r: &Rule, g: Option<&Game>, compatible: bool) {
        let i = self.market.selected;
        let versions: Vec<Release> = candidates(&self.rules.book, &r.id)
            .into_iter()
            .cloned()
            .collect();
        let installed_versions: Vec<_> = g
            .into_iter()
            .flat_map(|g| g.engines.iter().enumerate())
            .filter(|(_, e)| family(e) == r.id && e.visible(self.db.show_foreign))
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&r.name).font(cinema::face("display", 20.)));
            if compatible {
                ui.colored_label(LIME, "Data detected");
            }
            if !installed_versions.is_empty() {
                ui.colored_label(MUTED, format!("{} linked", installed_versions.len()));
            }
        });
        ui.label(&r.game);
        ui.add_space(4.);
        if let Some(latest) = versions.first() {
            self.release_row(ui, r, g, latest, compatible);
        }
        ui.collapsing("Versions & compatibility", |ui| {
            ui.label(format!("Data files   ·   {}", r.markers.join("   +   ")));
            ui.label(format!("Save group   ·   {}", r.saves.group()));
            let mut systems: BTreeSet<String> = BTreeSet::new();
            for p in &self.rules.book.rules.release {
                if p.engine == r.id
                    && (self.db.show_foreign || arch::native(&format!("{}-{}", p.os, p.arch)))
                {
                    systems.insert(format!("{} {}", p.os, p.arch));
                }
            }
            if !systems.is_empty() {
                ui.label(format!(
                    "Builds   ·   {}",
                    systems.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
            for release in versions.iter().skip(1) {
                self.release_row(ui, r, g, release, compatible)
            }
            for (j, e) in installed_versions {
                ui.separator();
                self.version_controls(ui, i, j, e);
            }
        });
    }
    fn release_row(
        &mut self,
        ui: &mut Ui,
        r: &Rule,
        g: Option<&Game>,
        p: &Release,
        compatible: bool,
    ) {
        let i = self.market.selected;
        let linked = g.is_some_and(|g| {
            g.engines
                .iter()
                .any(|e| e.receipt.release.as_ref() == Some(p))
        });
        if p.os == "macos" {
            let msg = if self.rules.book.revision == 1 {
                "Upstream app failed Apple signature checks. macOS may block launch."
            } else {
                "Apple verification runs during installation."
            };
            ui.colored_label(Color32::from_rgb(237, 183, 106), msg);
        }
        let current = g
            .and_then(|g| g.engines.get(g.active.wrapping_sub(1)))
            .and_then(|e| e.receipt.release.as_ref());
        let update = current.is_some_and(|prev| p.engine == prev.engine && newer(p, prev));
        ui.horizontal_wrapped(|ui| {
            let text = if linked {
                "Linked"
            } else if update {
                "Update"
            } else {
                "Install"
            };
            if ui
                .add_enabled(
                    compatible && !linked && self.trust_market(),
                    cinema::primary(text),
                )
                .on_disabled_hover_text(
                    "Requires matching local data, trusted publisher and an unlinked build.",
                )
                .clicked()
            {
                self.obtain(i, r.clone(), p.clone(), false);
            }
            ui.label(format!(
                "v{}    ·    {:.1} MB",
                p.version,
                p.size as f64 / 1e6
            ));
            ui.hyperlink_to("Source", &p.source);
            ui.label(RichText::new(format!("SHA-256   {}…", &p.sha256[..10])).color(MUTED))
                .on_hover_text(&p.sha256);
        });
    }
    fn version_controls(&mut self, ui: &mut Ui, i: usize, j: usize, e: &Engine) {
        let g = &self.db.games[i];
        let selected = g.active == j + 1;
        let active = g
            .engines
            .get(g.active.wrapping_sub(1))
            .and_then(|e| e.receipt.release.as_ref());
        let rollback = e
            .receipt
            .release
            .as_ref()
            .zip(active)
            .is_some_and(|(old, cur)| newer(cur, old));
        ui.horizontal_wrapped(|ui| {
            ui.strong(&e.name);
            if selected {
                ui.colored_label(LIME, "Selected");
            } else if ui
                .button(if rollback { "Roll back" } else { "Use version" })
                .clicked()
            {
                self.notice = match self.switch_version(i, j) {
                    Ok(()) => "Version selected. Automatic updates paused.".into(),
                    Err(e) => e.to_string(),
                };
            }
            if e.receipt.release.is_some()
                && selected
                && (!cfg!(target_os = "macos") || e.receipt.mac_verified)
            {
                let mut auto = e.receipt.auto;
                if ui
                    .checkbox(&mut auto, "Auto-update")
                    .on_hover_text(
                        "Install newer verified versions from this repository while idle.",
                    )
                    .changed()
                {
                    self.db.games[i].engines[j].receipt.auto = auto;
                    self.save()
                }
            }
            ui.label("My rating");
            let mut rating = e.receipt.rating;
            ComboBox::from_id_salt(("rating", i, j))
                .selected_text(if rating == 0 {
                    "Unrated".to_owned()
                } else {
                    format!("{rating} / 5")
                })
                .show_ui(ui, |ui| {
                    for n in 0..=5 {
                        ui.selectable_value(
                            &mut rating,
                            n,
                            if n == 0 {
                                "Unrated".to_owned()
                            } else {
                                format!("{n} / 5")
                            },
                        );
                    }
                });
            if rating != e.receipt.rating {
                self.db.games[i].engines[j].receipt.rating = rating;
                self.save()
            }
        });
        if e.receipt.release.is_some() {
            let scan = if e.receipt.scanned {
                "ClamAV passed at install"
            } else {
                "No antivirus scan recorded"
            };
            ui.label(RichText::new(scan).small().color(MUTED));
        }
        if e.receipt.pre_upgrade.is_dir() {
            ui.label(format!(
                "Prior saves   ·   {}",
                e.receipt.pre_upgrade.display()
            ));
        }
    }
}
