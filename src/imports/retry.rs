//! An attempt is persisted before dispatch. An interrupted worker can only
//! restart unattended when a listing or exact-content approval still applies.
use super::*;

const DELAYS: [u64; 3] = [15, 60, 300];

#[derive(Serialize, Deserialize, Clone, Default)]
pub(super) struct Attempt {
    retries: u8,
    // Zero means that the previous app process started dispatch.
    next: u64,
}

impl Job {
    fn bounded(&self) -> bool {
        self.automatic.is_some() || self.reviewed.is_some()
    }
    pub(super) fn waiting(&self) -> Option<u64> {
        self.attempt.as_ref().map(|a| a.next).filter(|v| *v != 0)
    }
    pub(super) fn ready(&self, remote: &str, paused: bool, now: u64) -> bool {
        (self.item.fields().2 == remote || (self.attempt.is_none() && self.automatic.is_none()))
            && self.error.is_none()
            && !(paused && self.automatic.is_some())
            && self.waiting().is_none_or(|at| at <= now)
    }
    pub(super) fn stopped(&self) -> bool {
        self.error
            .as_deref()
            .is_some_and(|e| e.starts_with("Stopped."))
    }
    pub(super) fn review_needed(&self) -> bool {
        self.error.as_deref().is_some_and(|e| {
            let lower = e.to_ascii_lowercase();
            [
                "files changed",
                "source changed",
                "source removed",
                "unapproved",
                "review the",
                "needs approval",
                "no longer linked",
                "permission changed",
                "folder overlaps",
                "sensitive",
                "unsupported",
                "changed during",
                "changed after",
                "changed since",
                "original library",
                "game data changes",
            ]
            .iter()
            .any(|term| lower.contains(term))
        })
    }
    pub(super) fn failed(&mut self, message: String, now: u64) {
        let transient = [
            "rclone failed.",
            "Worker interrupted",
            "Block worker stopped",
            "connection reset",
            "timed out",
            "temporarily unavailable",
        ]
        .iter()
        .any(|t| message.contains(t));
        let attempts = self.attempt.take().unwrap_or_default().retries;
        // Never retry stopped work, changed files, or unreviewed imports on a timer.
        if transient
            && !message.starts_with("Stopped.")
            && !message.to_ascii_lowercase().contains("changed")
            && self.bounded()
            && let Some(delay) = DELAYS.get(usize::from(attempts))
        {
            self.attempt = Some(Attempt {
                retries: attempts + 1,
                next: now.saturating_add(*delay),
            });
            self.error = None;
        } else {
            self.error = Some(message);
        }
    }
    fn dispatch(&mut self) -> bool {
        if self.attempt.as_ref().is_some_and(|a| a.next == 0) && !self.bounded() {
            self.failed(
                "Transfer interrupted before completion. Review the source before starting a new backup.".into(),
                recovery::now(),
            );
            return false;
        }
        self.attempt.get_or_insert_with(Attempt::default).next = 0;
        true
    }
    pub(super) fn retry(&mut self, remote: &str, explicit: bool) -> bool {
        if self.item.fields().2 != remote
            || self.review_needed()
            || (!explicit && self.stopped())
            || (self.error.is_none() && (!explicit || self.waiting().is_none()))
        {
            return false;
        }
        self.error = None;
        self.attempt = None;
        true
    }
}

impl App {
    pub(super) fn persist_dispatch(&mut self, index: usize) -> bool {
        let launch = self.db.imports[index].dispatch();
        if let Err(e) = self.db.save(&self.path) {
            let job = &mut self.db.imports[index];
            job.attempt = None;
            job.error = Some(format!(
                "Could not save the transfer queue. Check local storage and retry. {e}"
            ));
            return false;
        }
        launch
    }
    pub(super) fn stop_transfer(&mut self) {
        if let Some(w) = &self.transfers.worker {
            w.meter.lock().unwrap().stop = true;
            if let Some(job) = self.db.imports.iter_mut().find(|job| job.item == w.item) {
                job.failed(
                    "Stopped. Resume to reuse verified blocks.".into(),
                    recovery::now(),
                );
                self.save();
            }
        }
    }
    pub(super) fn retry_matching(&mut self, title: Option<&str>) -> usize {
        let mut count = 0;
        for job in &mut self.db.imports {
            if title.is_none_or(|t| t == job.item.fields().0)
                && !(self.db.pause_assets && job.automatic.is_some())
                && job.retry(&self.db.remote, false)
            {
                count += 1;
            }
        }
        if count != 0 {
            self.save();
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn job() -> Job {
        Job {
            item: Item::Part(Source {
                path: PathBuf::from("game"),
                entry: PathBuf::from("game"),
                remote: "vault".into(),
                kind: Kind::Data,
                title: "Example".into(),
            }),
            error: None,
            attempt: None,
            reviewed: Some("approved".into()),
            automatic: None,
        }
    }
    #[test]
    fn backoff_survives_restart_and_preserves_review() {
        let mut j = job();
        for delay in DELAYS {
            assert!(j.dispatch());
            j.failed("rclone failed.".into(), 100);
            j = serde_json::from_slice(&serde_json::to_vec(&j).unwrap()).unwrap();
            assert!(!j.ready("vault", false, 100 + delay - 1));
            assert!(j.ready("vault", false, 100 + delay));
            assert!(!j.ready("other", false, 100 + delay));
        }
        assert!(j.dispatch());
        j.failed("rclone failed.".into(), 500);
        assert!(!j.ready("vault", false, 900));
        assert!(!j.retry("other", true));
        assert!(j.retry("vault", false));
        assert_eq!(j.reviewed.as_deref(), Some("approved"));
    }
    #[test]
    fn interrupted_or_changed_scope_is_not_blindly_retried() {
        let mut j = job();
        assert!(j.dispatch());
        assert!(j.dispatch());
        j.failed("Files changed since review.".into(), 100);
        assert!(!j.retry("vault", true));
        j.reviewed = None;
        j.error = None;
        assert!(j.dispatch());
        assert!(!j.dispatch());
        assert!(!j.retry("vault", false));
        j.failed("Stopped. Resume to reuse verified blocks.".into(), 100);
        assert!(!j.retry("vault", false));
        assert!(j.retry("vault", true));
    }
    #[test]
    fn retry_is_scoped_and_preserves_blocked_jobs() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("library.json");
        let mut app = App::new(&Context::default(), path.clone(), Library::default());
        app.db.remote = "vault".into();
        app.db.pause_assets = true;
        for index in 0..6 {
            let mut j = job();
            j.error = Some("Network unavailable".into());
            let Item::Part(source) = &mut j.item else {
                unreachable!()
            };
            match index {
                1 => source.title = "Other".into(),
                2 => source.remote = "other vault".into(),
                3 => j.error = Some("Stopped.".into()),
                4 => j.error = Some("Files changed since approval".into()),
                5 => {
                    j.reviewed = None;
                    j.automatic = Some(("id".into(), "hash".into()));
                }
                _ => {}
            }
            app.db.imports.push(j);
        }
        assert_eq!(app.retry_matching(Some("Example")), 1);
        let saved = Library::load(&path)?;
        assert!(saved.imports[0].error.is_none());
        assert!(saved.imports[1..].iter().all(|j| j.error.is_some()));
        assert_eq!(app.retry_matching(None), 1);
        assert!(app.db.imports[1].error.is_none());
        assert!(app.db.imports[2..].iter().all(|j| j.error.is_some()));
        Ok(())
    }
}
