//! Pictures in conversation pages (#1848 row 3, PR 1): the service's side of
//! [`crate::reply_pictures`]. A picture of a reply or step is queued as the update comes in, made
//! on the picture thread, and put to the hub (`ui.asset.put`) only while the conversation's page
//! is in sight, before the tree that names it. Events only: no timer but the one deadline that
//! lets go of what is not made in time.

use super::*;
use crate::reply_pictures::{self as rp, Done, Outcome, PicState, Refusal};
use crate::saved;
use hideout_acp::model::{Item, PictureKey};

impl Service {
    /// Conversation `id`'s waiting pictures go to the picture queue. A conversation read from
    /// its record with no engine and no page in sight keeps them until its page is.
    pub(super) fn queue_pictures(&mut self, id: &str) {
        let live = self.runners.contains_key(id);
        let open = self.visible.contains(id);
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        if !c.has_jobs() || !(live || open) {
            return;
        }
        let now = Instant::now();
        let roots = crate::linked::Roots {
            folder: c.folder.clone(),
            outputs: self.generate.outputs().to_path_buf(),
            home: crate::search::user_home(),
        };
        for mut job in c.take_jobs() {
            job.roots = job.link.is_some().then(|| roots.clone());
            let (key, ident, chars) = (job.key.clone(), job.id, job.data.len());
            // Made before (the page was closed and opened again): nothing to make.
            if self.pictures.cache.get(id, &key, ident).is_some() {
                continue;
            }
            if !self.pictures.add(id, job, now) {
                log::info!(
                    "workbench: a picture is left out: not ready in time: {chars} characters"
                );
                if let Some(p) = c.pics.get_mut(&key) {
                    p.state = PicState::Line(Refusal::InTime);
                }
            }
        }
        self.pictures_pump();
    }

    /// The picture thread takes the next batch, if it is free.
    pub(super) fn pictures_pump(&mut self) {
        self.pictures
            .pump(Instant::now(), rp::to_loop(self.tx.clone()));
    }

    /// A batch of pictures is made: what each came to is set on its conversation, and the
    /// pages in sight are drawn again.
    pub(super) fn pictures_made(&mut self, made: rp::Made) {
        let done = self.pictures.made(made);
        let mut touched: Vec<String> = Vec::new();
        for Done {
            conv,
            key,
            id: ident,
            outcome,
        } in done
        {
            let refused = match outcome {
                Outcome::Refused(r) => Some((r, None)),
                Outcome::Unshown { why, show } => Some((why, Some(show))),
                Outcome::Thumb { .. } => None,
            };
            if let Some((r, show)) = refused {
                if let Some(p) = self
                    .convs
                    .get_mut(&conv)
                    .and_then(|c| c.pics.get_mut(&key))
                    .filter(|p| p.id == ident)
                {
                    // A linked file's line is logged where it is judged, without its path.
                    match &mut p.link {
                        Some(l) => l.show = show,
                        None => log::info!(
                            "workbench: a picture is left out: {}: {} characters",
                            r.reason(),
                            ident.chars
                        ),
                    }
                    p.state = PicState::Line(r);
                }
            }
            if !touched.contains(&conv) {
                touched.push(conv);
            }
        }
        for id in touched {
            self.show_pictures(&id, true);
            self.changed(&id);
        }
        self.pictures_pump();
    }

    /// Pictures that were not made in time are named, and their pages drawn again.
    pub(super) fn pictures_expire(&mut self, now: Instant) {
        let late = self.pictures.expire(now);
        let mut touched: Vec<String> = Vec::new();
        for (conv, key, ident) in late {
            log::info!(
                "workbench: a picture is left out: not ready in time: {} characters",
                ident.chars
            );
            if let Some(p) = self
                .convs
                .get_mut(&conv)
                .and_then(|c| c.pics.get_mut(&key))
                .filter(|p| p.id == ident && p.state == PicState::Waiting)
            {
                p.state = PicState::Line(Refusal::InTime);
                if !touched.contains(&conv) {
                    touched.push(conv);
                }
            }
        }
        for id in touched {
            self.changed(&id);
        }
        self.pictures_pump();
    }

    /// The made pictures of `id` are shown, when its page is in sight: each thumbnail is put to
    /// the hub (once) and the picture is ready for the tree to name. `put` false takes only the
    /// ones the hub already has (the tree an open answers with is drawn before the call that
    /// puts the rest can go). A picture whose thumbnail was let go from the cache and from the
    /// hub is made again from the conversation's record. True when something changed.
    pub(super) fn show_pictures(&mut self, id: &str, put: bool) -> bool {
        if !self.in_sight.contains(id) {
            return false;
        }
        let Some(c) = self.convs.get_mut(id) else {
            return false;
        };
        let mut changed = false;
        let waiting = c.job_keys();
        // Only the newest pictures are kept ready or made again: the page draws no others.
        let wanted = rp::wanted(c);
        let mut again: Vec<(hideout_acp::model::PictureKey, rp::Ident)> = Vec::new();
        for (key, pic) in c.pics.iter_mut() {
            if !wanted.contains(key) {
                continue;
            }
            let was_ready = match &pic.state {
                PicState::Waiting => false,
                PicState::Ready(_) => true,
                _ => continue,
            };
            match self.pictures.show(id, key, pic.id, put) {
                Some(shown) => {
                    if pic.state != PicState::Ready(shown.clone()) {
                        pic.state = PicState::Ready(shown);
                        changed = true;
                    }
                }
                None if put => {
                    // Not in the cache. Ready: the hub may still have it; if not, it is made
                    // again. Waiting: it is being made, or it has to be.
                    let hub_has =
                        matches!(&pic.state, PicState::Ready(s) if self.pictures.is_sent(&s.hash));
                    if was_ready && !hub_has {
                        pic.state = PicState::Waiting;
                        changed = true;
                    }
                    if !hub_has && !self.pictures.has_job(id, key) && !waiting.contains(key) {
                        again.push((key.clone(), pic.id));
                    }
                }
                None => {}
            }
        }
        if !again.is_empty() {
            self.pictures_again(id, &again);
        }
        changed
    }

    /// Makes the pictures `which` of conversation `id` again from its record (the transcript has
    /// every picture as it was received). Nothing is written.
    fn pictures_again(&mut self, id: &str, which: &[(hideout_acp::model::PictureKey, rp::Ident)]) {
        // A picture that can't be made again says so, once: it is never looked for twice.
        let gone = |me: &mut Self, keys: &[(hideout_acp::model::PictureKey, rp::Ident)]| {
            for (key, _) in keys {
                if let Some(p) = me.convs.get_mut(id).and_then(|c| c.pics.get_mut(key)) {
                    p.state = PicState::Line(Refusal::Unreadable);
                }
            }
        };
        let Some((mut scratch, folder)) = self.refold_for(id, which) else {
            return gone(self, which);
        };
        let cut = scratch.cut;
        let now = Instant::now();
        let mut found = Vec::new();
        let roots = crate::linked::Roots {
            folder,
            outputs: self.generate.outputs().to_path_buf(),
            home: crate::search::user_home(),
        };
        for mut job in scratch.take_jobs() {
            job.roots = job.link.is_some().then(|| roots.clone());
            if !which.iter().any(|(k, n)| *k == job.key && *n == job.id) {
                continue;
            }
            found.push(job.key.clone());
            let key = job.key.clone();
            if !self.pictures.add(id, job, now) {
                if let Some(p) = self.convs.get_mut(id).and_then(|c| c.pics.get_mut(&key)) {
                    p.state = PicState::Line(Refusal::InTime);
                }
            }
        }
        let missing: Vec<_> = which
            .iter()
            .filter(|(k, _)| !found.contains(k))
            .cloned()
            .collect();
        // Not in the record (as it stands): said as not made in time, never as unreadable.
        // One from before where a long record is read from won't come back by opening again.
        let why = if cut { Refusal::Page } else { Refusal::InTime };
        for (key, _) in &missing {
            if let Some(p) = self.convs.get_mut(id).and_then(|c| c.pics.get_mut(key)) {
                p.state = PicState::Line(why.clone());
            }
        }
        self.pictures_pump();
    }

    /// Conversation `id` folded again from its record, with jobs for the pictures `which` only,
    /// and its folder.
    fn refold_for(
        &mut self,
        id: &str,
        which: &[(PictureKey, rp::Ident)],
    ) -> Option<(Conversation, PathBuf)> {
        let folder = PathBuf::from(&self.store.get(id)?.folder);
        let record = self.store.read_record(id).ok()?;
        // Only these pictures get a job, with no budget to run out on the way.
        let mut scratch =
            Conversation::new(folder.clone(), &self.engine.short, &self.engine.safe_mode);
        scratch.session = self.convs.get(id).and_then(|c| c.session.clone());
        scratch.only = Some(which.to_vec());
        transcript::fold_record(&mut scratch, &record);
        Some((scratch, folder))
    }

    /// The picture a button under turn `turn`'s item `item` (a step's `k`-th) stands for.
    fn button_key(
        &self,
        id: &str,
        turn: usize,
        item: usize,
        k: Option<usize>,
    ) -> Option<PictureKey> {
        let c = self.convs.get(id)?;
        match (c.thread.turns.get(turn)?.items.get(item)?, k) {
            (Item::Picture(p), None) => Some(PictureKey::Reply(p.ordinal)),
            (Item::Tool(t), Some(k)) => Some(PictureKey::Step(t.id.clone(), k)),
            _ => None,
        }
    }

    /// Save a copy under an inline picture: its bytes are read from the record and written off
    /// the app's thread; the outcome comes back as [`live::Input::PictureSaved`].
    pub(super) fn picture_save(
        &mut self,
        id: &str,
        turn: usize,
        item: usize,
        k: Option<usize>,
    ) -> Result<Value, RpcError> {
        let no = || RpcError::new(code::UNSUPPORTED, "no such control");
        let key = self.button_key(id, turn, item, k).ok_or_else(no)?;
        let c = self.convs.get_mut(id).ok_or_else(no)?;
        let engine = c.engine.clone();
        let pic = c
            .pics
            .get_mut(&key)
            .filter(|p| p.link.is_none() && matches!(p.state, PicState::Ready(_)))
            .ok_or_else(no)?;
        if pic.acts.saving {
            return Ok(json!({}));
        }
        pic.acts.saving = true;
        pic.acts.note = None;
        let which = [(key.clone(), pic.id)];
        let job = self.refold_for(id, &which).and_then(|(mut scratch, _)| {
            scratch
                .take_jobs()
                .into_iter()
                .find(|j| j.key == which[0].0 && j.id == which[0].1)
        });
        let Some(job) = job else {
            self.picture_saved(id, &key, Err(saved::Failed::Picture));
            return Ok(json!({}));
        };
        let (to, tx) = (self.pictures_folder.clone(), self.tx.clone());
        let (conv, pic) = (id.to_string(), key.clone());
        let started = live::background("workbench-save", move || {
            let outcome = saved::save(to.as_deref(), &engine, job.kind, &job.data);
            let _ = tx.send(live::Input::PictureSaved {
                id: conv,
                key: pic,
                outcome,
            });
        });
        if !started {
            self.picture_saved(id, &key, Err(saved::Failed::Write));
        }
        Ok(json!({}))
    }

    /// Save a copy ended.
    pub(super) fn picture_saved(
        &mut self,
        id: &str,
        key: &PictureKey,
        outcome: Result<PathBuf, saved::Failed>,
    ) {
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        let engine = c.engine.clone();
        let Some(p) = c.pics.get_mut(key) else {
            return;
        };
        p.acts.saving = false;
        match outcome {
            Ok(path) => {
                p.acts.saved = Some(path);
                p.acts.note = None;
            }
            Err(why) => {
                log::info!("workbench: a copy of a picture was not saved: {why:?}");
                p.acts.note = Some(rp::words::not_saved(why, &engine));
            }
        }
        self.changed(id);
    }

    /// Show file beside a linked picture, or for a saved copy: its path is checked again off the app's thread, then
    /// shown in File Explorer; the outcome comes back as [`live::Input::PictureShown`].
    pub(super) fn picture_show(
        &mut self,
        id: &str,
        turn: usize,
        item: usize,
        k: Option<usize>,
    ) -> Result<Value, RpcError> {
        let no = || RpcError::new(code::UNSUPPORTED, "no such control");
        let key = self.button_key(id, turn, item, k).ok_or_else(no)?;
        let c = self.convs.get(id).ok_or_else(no)?;
        let pic = c.pics.get(&key).ok_or_else(no)?;
        // A linked picture's file (shown, or in its line), or the copy saved of an inline one.
        let copy = pic.link.is_none();
        let (name, path) = match &pic.link {
            Some(l) => {
                let shown = matches!(pic.state, PicState::Ready(_));
                let path = l.show.clone().or_else(|| l.path.clone().filter(|_| shown));
                (l.name.clone(), path.ok_or_else(no)?)
            }
            None => {
                let path = pic.acts.saved.clone().ok_or_else(no)?;
                let name = path.file_name().ok_or_else(no)?;
                (name.to_string_lossy().into_owned(), path)
            }
        };
        let to = self.pictures_folder.clone();
        let roots = crate::linked::Roots {
            folder: c.folder.clone(),
            outputs: self.generate.outputs().to_path_buf(),
            home: crate::search::user_home(),
        };
        let (reveal, tx) = (self.reveal.clone(), self.tx.clone());
        let (conv, pic) = (id.to_string(), key.clone());
        let started = live::background("workbench-show", move || {
            let checked = if copy {
                saved::check(&path, &name, to.as_deref())
            } else {
                crate::linked::check(&path, &name, &roots)
            };
            let outcome = checked.map(|()| {
                reveal(&path)
                    .inspect_err(|e| log::warn!("workbench: Show file: {e}"))
                    .is_ok()
            });
            let _ = tx.send(live::Input::PictureShown {
                id: conv,
                key: pic,
                outcome,
            });
        });
        if !started {
            self.picture_shown(id, &key, Ok(false));
        }
        Ok(json!({}))
    }

    /// Show file ended: true File Explorer opened, false it didn't, or why the file isn't shown.
    pub(super) fn picture_shown(
        &mut self,
        id: &str,
        key: &PictureKey,
        outcome: Result<bool, Refusal>,
    ) {
        let Some(p) = self.convs.get_mut(id).and_then(|c| c.pics.get_mut(key)) else {
            return;
        };
        if !matches!(p.state, PicState::Line(_)) {
            // Under a shown picture: the picture stays, and a line says what didn't happen.
            let linked = p.link.as_ref().and_then(|l| l.path.clone());
            let Some(path) = linked.or_else(|| p.acts.saved.clone()) else {
                return;
            };
            p.acts.note = match outcome {
                Ok(true) => None,
                Ok(false) => Some(crate::linked::no_explorer(&path)),
                Err(why @ Refusal::Missing(..)) => Some(why.words("")),
                Err(_) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let name = crate::linked::shown(&name, crate::linked::NAME_CHARS);
                    Some(rp::words::not_selected(&name))
                }
            };
            return self.changed(id);
        }
        let Some(l) = p.link.as_mut() else {
            return;
        };
        let Some(path) = l.show.clone() else {
            return;
        };
        match outcome {
            Ok(true) => l.note = None,
            Ok(false) => l.note = Some(crate::linked::no_explorer(&path)),
            Err(why) => {
                l.show = None;
                l.note = None;
                p.state = PicState::Line(why);
            }
        }
        self.changed(id);
    }

    /// Show file on the line about a long conversation's left-out start: its record is selected
    /// in File Explorer (never opened), off the app's thread.
    pub(super) fn record_show(&mut self, id: &str) -> Result<Value, RpcError> {
        if !self.convs.get(id).is_some_and(|c| c.cut) {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        }
        let path = self.store.transcript(id);
        let (reveal, tx, conv) = (self.reveal.clone(), self.tx.clone(), id.to_string());
        let started = live::background("workbench-show", move || {
            let opened = reveal(&path)
                .inspect_err(|e| log::warn!("workbench: Show file: {e}"))
                .is_ok();
            let _ = tx.send(live::Input::RecordShown { id: conv, opened });
        });
        if !started {
            self.record_shown(id, false);
        }
        Ok(json!({}))
    }

    /// Show file of the record ended.
    pub(super) fn record_shown(&mut self, id: &str, opened: bool) {
        let path = self.store.transcript(id);
        if let Some(c) = self.convs.get_mut(id) {
            c.record_note = (!opened).then(|| crate::page::record_at(&path.display().to_string()));
            self.changed(id);
        }
    }

    /// Conversation page `id` came into sight or went out of it (`ui.visibility`).
    pub(super) fn pictures_sight(&mut self, id: &str, state: &str) {
        match state {
            "visible" => {
                self.in_sight.insert(id.to_string());
                // What was let go for want of time is tried again now that it is wanted.
                if let Some(c) = self.convs.get_mut(id) {
                    let wanted = rp::wanted(c);
                    for (k, p) in c.pics.iter_mut() {
                        if p.state == PicState::Line(Refusal::InTime) && wanted.contains(k) {
                            p.state = PicState::Waiting;
                        }
                    }
                }
                self.queue_pictures(id);
                if self.show_pictures(id, true) {
                    self.changed(id);
                }
            }
            "hidden" => {
                self.in_sight.remove(id);
            }
            _ => {
                self.in_sight.remove(id);
                self.pictures.drop_jobs(id);
            }
        }
    }
}
