// The device keeps the reviewed snapshot IDs, never executable commands or
// a serialized install plan. Rebuild against the current inventory on dispatch.
use super::*;

#[derive(Serialize, Deserialize)]
pub(crate) struct Ticket {
    pub title: String,
    binding: String,
    pub(crate) remote: String,
    vault: Option<String>,
    destination: PathBuf,
    selected: Vec<String>,
    config: Option<restore::config::Selection>,
    pub error: Option<String>,
}
fn binding(g: &Game) -> Result<String> {
    if !g.install_id.is_empty() {
        return vault::digest(
            serde_json::to_vec(&(
                &g.install_id,
                &g.sync_vault,
                &g.sync_data,
                &g.data,
                &g.launch,
            ))?
            .as_slice(),
        );
    }
    vault::digest(
        serde_json::to_vec(&(
            &g.sync_id,
            &g.sync_vault,
            &g.sync_data,
            &g.data,
            &g.launch,
            &g.title,
        ))?
        .as_slice(),
    )
}
pub(crate) struct Worker {
    pub index: usize,
    pub title: String,
    pub meter: traffic::Meter,
    pub started: std::time::Instant,
    rx: mpsc::Receiver<Result<Completed>>,
}
impl Ticket {
    fn plan(&self, app: &App) -> Result<Plan> {
        ensure!(
            self.remote == app.db.remote && self.vault == app.live.vault,
            "Reconnect the approved library."
        );
        let mut found = app
            .db
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| binding(g).ok().as_ref() == Some(&self.binding));
        let (i, _) = found
            .next()
            .context("Game changed. Review the restore again.")?;
        ensure!(
            found.next().is_none(),
            "Ambiguous game. Review the restore again."
        );
        let selected = self
            .selected
            .iter()
            .map(|id| {
                app.snapshots
                    .iter()
                    .find(|s| s.listed_id == *id)
                    .cloned()
                    .context("Selected version unavailable. Refresh the library.")
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Plan::new(app, i, self.destination.clone(), selected)?.with_config(self.config.clone()))
    }
}
impl App {
    pub(crate) fn restore_queued(&self, i: usize) -> bool {
        self.db.games.get(i).is_some_and(|g| {
            self.db
                .restores
                .iter()
                .any(|t| t.remote == self.db.remote && binding(g).ok().as_ref() == Some(&t.binding))
        })
    }
    pub(crate) fn queue_restore(&mut self, plan: Plan) -> Result<()> {
        ensure!(!self.restore_queued(plan.index), "Already in Transfers.");
        self.db.restores.push(Ticket {
            title: plan.original.title.clone(),
            binding: binding(&plan.original)?,
            remote: plan.remote,
            vault: plan.vault,
            destination: plan.destination,
            selected: plan.selected.into_iter().map(|s| s.listed_id).collect(),
            config: plan.config,
            error: None,
        });
        if let Err(e) = self.db.save(&self.path) {
            self.db.restores.pop();
            return Err(e);
        }
        self.notice.clear();
        self.live.changed();
        Ok(())
    }
    pub(crate) fn poll_downloads(&mut self, ctx: &Context) {
        if let Some(worker) = &self.download {
            ctx.request_repaint_after(Duration::from_millis(160));
            if self.cloud.engaged()
                || self.pending.is_some()
                || self.edit.is_some()
                || self.manager.is_some()
            {
                return;
            }
            let result = match worker.rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(anyhow::anyhow!(
                    "Restore interrupted. Retry to reuse verified blocks."
                )),
            };
            let worker = self.download.take().unwrap();
            let index = worker.index;
            let mut ticket = self.db.restores.remove(index);
            let outcome = result.and_then(|completed| self.finish_install(completed));
            self.transfers
                .dash
                .finish_download(outcome.as_ref().err().map(ToString::to_string));
            match outcome {
                Ok(msg) => self.notice = format!("Restored {}. {msg}", ticket.title),
                Err(e) => {
                    ticket.error = Some(format!("{e:#}"));
                    self.notice = format!("Restore paused for {}. See Transfers.", ticket.title);
                    self.db.restores.insert(index, ticket);
                    self.save();
                }
            }
            return;
        }
        if self.db.restores.is_empty()
            || !self.listed
            || self.transfers.unavailable
            || self.cloud.engaged()
            || self.importing()
            || self.pending.is_some()
            || self.edit.is_some()
            || self.manager.is_some()
        {
            return;
        }
        let Some(index) = self
            .db
            .restores
            .iter()
            .position(|t| t.remote == self.db.remote && t.error.is_none())
        else {
            return;
        };
        let ticket = &self.db.restores[index];
        let plan = match ticket.plan(self) {
            Ok(p) => p,
            Err(e) => {
                self.db.restores[index].error = Some(format!("{e:#}"));
                self.save();
                return;
            }
        };
        let title = ticket.title.clone();
        let meter = self.transfers.dash.begin_download(&title);
        let component = if plan.selected.len() == 1 {
            collection_ui::label(&plan.selected[0].kind)
        } else {
            format!("{} components", plan.selected.len())
        };
        self.transfers
            .dash
            .describe(&meter, plan.index, &self.db, &component, "Restoring game");
        let (tx, rx) = mpsc::channel();
        self.download = Some(Worker {
            rx,
            index,
            title,
            meter: meter.clone(),
            started: std::time::Instant::now(),
        });
        let v = self.db.vault();
        std::thread::spawn(move || {
            traffic::enter(Some(meter));
            let _ = tx.send(plan.run(v));
        });
        ctx.request_repaint_after(Duration::from_millis(150));
    }
}
