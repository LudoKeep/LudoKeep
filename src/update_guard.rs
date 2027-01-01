//! Cooperative local updates. The UI thread owns the decision and stops
//! scheduling work before acknowledging. Never infer idle from subprocesses.
use super::*;

impl App {
    pub(crate) fn transfer_busy(&self) -> bool {
        self.pending.is_some()
            || self.importing()
            || self.cloud.engaged()
            || self.integrity.running()
            || self.live.running()
            || self.organizer.running()
    }

    pub(crate) fn update_busy(&self) -> bool {
        self.transfer_busy()
            || self.setup.is_some()
            || !self.db.imports.is_empty()
            || !self.db.restores.is_empty()
            || self.transfer_review_pending()
            || self.meta.working()
            || self.rules.fetching()
            || self.manager.is_some()
            || self.edit.is_some()
            || self.engines_ui.folder.is_some()
            || self.cloud.dialog.is_some()
            || self.restore.is_some()
            || self.market.choices.is_some()
            || self.view.groups.is_some()
    }

    pub(crate) fn update_requested(&mut self) -> bool {
        if self.closing_for_update {
            return true;
        }
        let request = self
            .path
            .with_file_name(format!(".update-{}", std::process::id()));
        let Ok(m) = request.symlink_metadata() else {
            return false;
        };
        if !m.is_dir()
            || !m
                .modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age < Duration::from_secs(10))
        {
            return false;
        }
        let busy = self.update_busy();
        let response = request.with_extension(if busy { "busy" } else { "ready" });
        // If the updater withdrew its request, never quit.
        self.closing_for_update = fs::rename(request, response).is_ok() && !busy;
        self.closing_for_update
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn update_refused_between_downloads_and_until_result_consumed() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut app = App::new(
            &Context::default(),
            tmp.path().join("library.json"),
            Library::default(),
        );
        let request = tmp.path().join(format!(".update-{}", std::process::id()));
        let (tx, rx) = mpsc::channel();
        app.pending = Some(rx);
        for finished in [false, true] {
            if finished {
                tx.send(Ok(Task::Verified)).unwrap();
            }
            fs::create_dir(&request)?;
            assert!(!app.update_requested());
            fs::remove_dir(request.with_extension("busy"))?;
        }
        app.pending = None;
        fs::create_dir(&request)?;
        app.edit = Some((0, Game::default()));
        assert!(!app.update_requested());
        fs::remove_dir(request.with_extension("busy"))?;
        app.edit = None;
        assert!(!app.update_requested());
        fs::create_dir(&request)?;
        assert!(app.update_requested());
        assert!(request.with_extension("ready").is_dir());
        assert!(app.update_requested());
        Ok(())
    }
}
