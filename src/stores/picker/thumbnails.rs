use super::*;
use metadata::matching::search_key;
use std::collections::HashMap;

struct Row {
    art: Option<TextureHandle>,
    id: Option<u32>,
    due: Instant,
}

#[derive(Default)]
pub(super) struct Thumbnails {
    rows: HashMap<PathBuf, Row>,
    titles: HashMap<String, u32>,
    pending: HashMap<u32, mpsc::Receiver<Option<TextureHandle>>>,
    // Keep misses too, so unavailable art doesn't trigger a request every frame.
    cache: HashMap<u32, (Instant, Option<TextureHandle>)>,
}

impl Thumbnails {
    pub(super) fn refresh(&mut self) {
        self.rows.clear();
        self.cache.retain(|_, (_, art)| art.is_some());
    }

    pub(super) fn poll(&mut self) {
        self.pending.retain(|&id, rx| {
            let art = match rx.try_recv() {
                Ok(t) => t,
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(_) => None,
            };
            if self.cache.len() >= 128
                && let Some((&old, _)) = self.cache.iter().min_by_key(|(_, (at, _))| *at)
            {
                self.cache.remove(&old);
            }
            self.cache.insert(id, (Instant::now(), art));
            false
        });
        if self.rows.len() > 256 {
            self.rows.clear();
        }
    }

    fn resolve(&mut self, g: &Game, book: &ludokeep::Catalog) -> Option<u32> {
        if let Ok(id) = g.info.steam_id.parse::<u32>()
            && id != 0
        {
            return Some(id);
        }
        if g.info.skip_match {
            return None;
        }
        if let Some(&id) = book.steam.get(g.title.trim())
            && id != 0
        {
            return Some(id);
        }
        let key = search_key(&g.title);
        if key.len() < 3 {
            return None;
        }
        if self.titles.is_empty() {
            for (name, &id) in &book.steam {
                // Zero marks ambiguous normalized names. Never pick a partial match.
                self.titles
                    .entry(search_key(name))
                    .and_modify(|old| {
                        if *old != id {
                            *old = 0
                        }
                    })
                    .or_insert(id);
            }
        }
        self.titles.get(&key).copied().filter(|id| *id != 0)
    }

    pub(super) fn get(
        &mut self,
        ctx: &Context,
        item: &Install,
        book: &ludokeep::Catalog,
        online: bool,
    ) -> Option<&TextureHandle> {
        if !self.rows.contains_key(&item.path) {
            let mut local = item.game.clone();
            local.local_info();
            let id = self.resolve(&local, book);
            if let Some(id) = id {
                local.info.steam_id = id.to_string();
            }
            local.steam_art(book);
            let art = [&local.art, &local.cover]
                .into_iter()
                .filter(|p| !p.as_os_str().is_empty())
                .find_map(|p| load_image(ctx, p, 160, 120));
            self.rows.insert(
                item.path.clone(),
                Row {
                    art,
                    id,
                    due: Instant::now() + Duration::from_millis(220),
                },
            );
        }
        let row = &self.rows[&item.path];
        if row.art.is_some() || !online {
            return row.art.as_ref();
        }
        let id = row.id?;
        if let Some((used, art)) = self.cache.get_mut(&id) {
            *used = Instant::now();
            return art.as_ref();
        }
        // No queue. When a slot frees up, only rows still on screen compete for it.
        if self.pending.len() < 3 && !self.pending.contains_key(&id) {
            if let Some(wait) = row.due.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(wait);
            } else {
                let (tx, rx) = mpsc::channel();
                self.pending.insert(id, rx);
                let wake = ctx.clone();
                std::thread::spawn(move || {
                    let art = metadata::preview_thumbnail(id).map(|img| tex(&wake, img));
                    let _ = tx.send(art);
                    wake.request_repaint();
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_art_offline_and_late_results() -> Result<()> {
        let ctx = Context::default();
        let mut book = ludokeep::Catalog::bundled()?;
        book.steam.insert("Fixture: Game".into(), 41);
        book.steam.insert("Fixture Game".into(), 42);
        let mut thumbs = Thumbnails::default();
        let dir = tempfile::tempdir()?;
        let mut g = Game {
            title: "fixture-game".into(),
            data: dir.path().to_owned(),
            ..Default::default()
        };
        assert_eq!(thumbs.resolve(&g, &book), None);
        g.title = "GTA Vice City".into();
        assert_eq!(thumbs.resolve(&g, &book), Some(12110));
        g.info.steam_id = "620".into();
        let item = Install::new(g, Source::Steam);
        assert!(thumbs.get(&ctx, &item, &book, false).is_none());
        assert_eq!(thumbs.rows[&item.path].id, Some(620));
        thumbs.rows.get_mut(&item.path).unwrap().due = Instant::now();
        assert!(thumbs.get(&ctx, &item, &book, false).is_none());
        assert!(thumbs.pending.is_empty());
        let (tx, rx) = mpsc::channel();
        thumbs.pending.insert(620, rx);
        let art = ctx.load_texture(
            "online",
            ColorImage::new([2, 2], LIME),
            TextureOptions::LINEAR,
        );
        let id = art.id();
        tx.send(Some(art)).unwrap();
        thumbs.poll();
        assert!(thumbs.get(&ctx, &item, &book, false).is_none());
        assert_eq!(thumbs.get(&ctx, &item, &book, true).unwrap().id(), id);
        image::RgbImage::new(20, 10).save(dir.path().join("cover.png"))?;
        thumbs.refresh();
        assert_ne!(thumbs.get(&ctx, &item, &book, true).unwrap().id(), id);
        assert!(thumbs.get(&ctx, &item, &book, false).is_some());
        Ok(())
    }

    #[test]
    fn scrolling_only_schedules_visible_rows() -> Result<()> {
        let ctx = Context::default();
        let book = ludokeep::Catalog::bundled()?;
        let mut thumbs = Thumbnails::default();
        let item = Install::new(
            Game {
                title: "OpenTTD".into(),
                ..Default::default()
            },
            Source::Local,
        );
        thumbs.get(&ctx, &item, &book, true);
        thumbs.rows.get_mut(&item.path).unwrap().due = Instant::now();
        let mut senders = Vec::new();
        for id in 1..=3 {
            let (tx, rx) = mpsc::channel();
            thumbs.pending.insert(id, rx);
            senders.push(tx);
        }
        thumbs.get(&ctx, &item, &book, true);
        assert_eq!(thumbs.pending.len(), 3);
        // Scrolled away before a slot freed up. Polling must not enqueue the old row.
        drop(senders);
        thumbs.poll();
        assert!(thumbs.pending.is_empty());
        let (tx, rx) = mpsc::channel();
        thumbs.pending.insert(1536610, rx);
        thumbs.get(&ctx, &item, &book, true);
        tx.send(None).unwrap();
        thumbs.poll();
        assert!(thumbs.get(&ctx, &item, &book, true).is_none());
        assert!(thumbs.pending.is_empty());
        Ok(())
    }
}
