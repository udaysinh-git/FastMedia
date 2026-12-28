//! Names on all saved servers, for `?`. The question goes out a moment after the last key, and the
//! rows come as the servers answer.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::Context;
use fm_engine::{Search, SearchHit, SearchNews, Servers};
use fm_ui::t;

use super::find::{Folded, Rank, Typed};
use super::{Aim, Hit};
use crate::places::explain;

/// Nobody has finished a word sooner.
const PAUSE: Duration = Duration::from_millis(350);
/// One letter is in every name.
const SHORTEST: usize = 2;
/// Nobody scrolls further.
const MOST: usize = 500;

struct Row {
    rank: (Rank, u32),
    hit: SearchHit,
    lit: Vec<Range<usize>>,
}

#[derive(Default)]
pub(super) struct Hunt {
    typed: String,
    due: Option<Instant>,
    search: Option<Search>,
    found: Vec<Row>,
    failed: Vec<(String, String)>,
}

impl Hunt {
    /// Another text. Ends the search for the last one.
    pub fn ask(&mut self, text: &str, ctx: &Context) {
        let text = text.trim();
        if text == self.typed {
            return;
        }
        *self = Self {
            typed: text.to_owned(),
            ..Self::default()
        };
        if text.chars().count() >= SHORTEST {
            self.due = Some(Instant::now() + PAUSE);
            ctx.request_repaint_after(PAUSE);
        }
    }

    pub fn is_going_on(&self) -> bool {
        self.due.is_some() || self.search.is_some()
    }

    /// Starts what is due and takes the news. Returns whether there are other rows.
    pub fn go_on(&mut self, servers: Option<&Servers>, ctx: &Context) -> bool {
        if let Some(due) = self.due {
            let left = due.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                ctx.request_repaint_after(left);
                return false;
            }
            self.due = None;
            let ctx = ctx.clone();
            let wake = Arc::new(move || ctx.request_repaint());
            match servers.map(|servers| servers.search(&self.typed, wake)) {
                Some(Ok(search)) => self.search = Some(search),
                Some(Err(error)) => tracing::warn!(error, "cannot search the servers"),
                None => {}
            }
        }
        let Some(search) = &self.search else {
            return false;
        };
        let is_over = search.is_over();
        let news = search.news();
        if is_over {
            self.search = None;
        }
        let is_new = !news.is_empty();
        let typed = Typed::new(&self.typed);
        for news in news {
            match news {
                SearchNews::Found(hits) => self.found.extend(hits.into_iter().map(|hit| {
                    let found = Folded::new(&hit.name).find(&typed, None);
                    // The words can stand in the middle of others.
                    let found = found.map(|found| (found.rank, found.lit));
                    let (rank, lit) = found.unwrap_or(((Rank::Letters, u32::MAX), Vec::new()));
                    Row { rank, hit, lit }
                })),
                SearchNews::Failed { place, open, error } => {
                    let text = t!("palette-not-searched", place = place, why = explain(&error));
                    self.failed.push((text, open));
                }
            }
        }
        if is_new {
            // Stable, so the rows of one rank stay as they came.
            self.found.sort_by_key(|row| row.rank);
            self.found.truncate(MOST);
        }
        is_new || is_over
    }

    pub fn hits(&self) -> Vec<Hit> {
        let found = self.found.iter().map(|Row { hit, lit, .. }| Hit {
            aim: Aim::Place(PathBuf::from(&hit.open)),
            title: hit.name.clone(),
            lit: lit.clone(),
            place: Some(hit.place.clone()),
            line: false,
        });
        let failed = self
            .failed
            .iter()
            .enumerate()
            .map(|(at, (text, open))| Hit {
                aim: Aim::Place(PathBuf::from(open)),
                title: text.clone(),
                lit: Vec::new(),
                place: None,
                line: at == 0 && !self.found.is_empty(),
            });
        found.chain(failed).collect()
    }
}
