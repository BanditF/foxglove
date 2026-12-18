//! Pictures in conversation pages (#1848 row 3, PR 1): the service's side of
//! [`crate::reply_pictures`]. A picture of a reply or step is queued as the update comes in, made
//! on the picture thread, and put to the hub (`ui.asset.put`) only while the conversation's page
//! is in sight, before the tree that names it. Events only: no timer but the one deadline that
//! lets go of what is not made in time.

use super::*;
use crate::reply_pictures::{self as rp, Done, Outcome, PicState, Refusal};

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
        for job in c.take_jobs() {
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
            if let Outcome::Refused(r) = outcome {
                log::info!(
                    "workbench: a picture is left out: {}: {} characters",
                    r.reason(),
                    ident.chars
                );
                if let Some(p) = self
                    .convs
                    .get_mut(&conv)
                    .and_then(|c| c.pics.get_mut(&key))
                    .filter(|p| p.id == ident)
                {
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
        let Some(e) = self.store.get(id).cloned() else {
            return gone(self, which);
        };
        let Ok(lines) = self.store.read_transcript(id) else {
            return gone(self, which);
        };
        // Only these pictures get a job, with no budget to run out on the way.
        let mut scratch = Conversation::new(
            PathBuf::from(&e.folder),
            &self.engine.short,
            &self.engine.safe_mode,
        );
        scratch.session = self.convs.get(id).and_then(|c| c.session.clone());
        scratch.only = Some(which.to_vec());
        transcript::fold(&mut scratch, &lines);
        let now = Instant::now();
        let mut found = Vec::new();
        for job in scratch.take_jobs() {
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
        for (key, _) in &missing {
            if let Some(p) = self.convs.get_mut(id).and_then(|c| c.pics.get_mut(key)) {
                p.state = PicState::Line(Refusal::InTime);
            }
        }
        self.pictures_pump();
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
