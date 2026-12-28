//! Thumbnails before anybody asks for them: the rest of the open folder, then the folders around
//! it, then the places of the user. Only for the store, one folder at a time, and only while the
//! user does nothing.
//!
//! What comes next is found anew each time, so work that was stopped goes on where it was: the
//! store knows what is done. `14-fast-thumbnails-pipeline.md` has the plan.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fm_cache::{KnownFolder, NewThumb, StoredThumb, ThumbStore, Tier};
use fm_core::trace::{self, Stage};
use fm_core::{
    Cancel, DecodeError, DemandMode, EntryFlags, GridSource, Location, MediaKind, PlaceId, SetId,
    SetSnapshot, ThumbBucket, VPath, Version,
};
use fm_vfs::{FolderView, ListRequest, ListSource, OnScreen};

use super::folder::{self, Folders};
use super::job::{Maker, ThumbJob, is_exact};
use super::known::KnownSet;
use super::net_lane::{self, ServerJob};
use super::{Core, Pace, ThumbKinds, is_decoded};
use crate::MediaThumbs;
use crate::job::{Bench, Gpu, JobId};

/// Nothing has happened for this long before the open folder and those on screen are read.
const REST: Duration = Duration::from_millis(500);
/// The same for all others.
const LONG_REST: Duration = Duration::from_secs(5);
/// From then on two folders are read at the same time.
const DEEP_REST: Duration = Duration::from_secs(60);
/// Until the next look at the power supply.
const NO_POWER: Duration = Duration::from_secs(120);
/// Between two looks at power, memory and the size of the store while files are read.
const LOOK: Duration = Duration::from_secs(3);
/// A folder that was read is not looked at again for this long, unless it says that it has changed.
const FRESH: Duration = Duration::from_secs(600);
/// Items of a folder that are read. The rest is made when somebody looks at it.
const MOST: usize = 2000;
const MOST_OPEN: usize = 20_000;
/// Folders beside the open one, the newest first.
const SIBLINGS: usize = 64;
/// Until another folder is opened.
const ROUND_FOLDERS: usize = 256;
const ROUND_FILES: usize = 20_000;
/// Levels that are read below a folder of the settings.
const LEVELS: u8 = 4;
/// Names in one request to a server.
const BATCH: usize = 64;
/// Files of a server that fail one after the other.
const GIVE_UP: usize = 3;
/// A battery has to have more than this, in percent.
const CHARGE: u8 = 50;

/// How far thumbnails are made ahead.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum IndexScope {
    /// Only the rest of the open folder.
    Folder,
    /// Also the folders in it, beside it and above it.
    #[default]
    Near,
    /// Also the places of the user.
    Places,
}

/// What the user has chosen.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IndexRules {
    pub scope: IndexScope,
    /// Pinned and recent folders of this computer, as paths.
    pub places: Vec<String>,
    /// Folders to prepare with those below them, as paths or addresses. The only ones on servers.
    pub folders: Vec<String>,
    /// Never read, with all that is in them.
    pub private: Vec<String>,
    /// Also on a battery that is more than half full.
    pub on_battery: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndexPower {
    Mains,
    /// With the charge in percent, if it is known.
    Battery(Option<u8>),
}

/// What the engine cannot ask the system itself.
#[derive(Clone, Copy)]
pub struct IndexHost {
    pub power: fn() -> IndexPower,
    /// Lets the calling thread stand back behind all others, or come forward again.
    pub background: fn(bool),
    /// Whether a folder may be read without being asked for.
    pub may_read: fn(&Path) -> bool,
}

/// How far the work is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IndexStatus {
    /// Thumbnails that were made since the start.
    pub made: u64,
    /// Folders that are being read.
    pub running: usize,
    /// How often everything around an open folder was ready.
    pub rounds: u64,
}

#[derive(Default)]
pub(crate) struct Report {
    made: AtomicU64,
    running: AtomicUsize,
    rounds: AtomicU64,
}

impl Report {
    pub fn status(&self) -> IndexStatus {
        IndexStatus {
            made: self.made.load(Ordering::Relaxed),
            running: self.running.load(Ordering::Relaxed),
            rounds: self.rounds.load(Ordering::Relaxed),
        }
    }
}

/// Files that nobody can make a thumbnail of, in this session.
#[derive(Default)]
struct Hopeless(Mutex<HashSet<(Location, Version)>>);

impl Hopeless {
    fn has(&self, file: &(Location, Version)) -> bool {
        let files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        files.contains(file)
    }

    fn add(&self, file: (Location, Version)) {
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        files.insert(file);
    }
}

#[derive(Default)]
pub(crate) struct Index {
    rules: Option<IndexRules>,
    host: Option<IndexHost>,
    pub report: Arc<Report>,
    hopeless: Arc<Hopeless>,
    /// The folder that everything is around.
    root: Option<Root>,
    running: Vec<Running>,
    /// What is ready, and since when.
    done: HashMap<(Location, ThumbBucket), (Amount, Duration)>,
    /// Folders of the settings and those found below them, with the levels that are left.
    places: VecDeque<(Location, u8)>,
    places_at: Option<Duration>,
    /// The user has done something then, or something was made for him.
    acted: Duration,
    /// There was no power or memory to spare. Until this time.
    waits: Option<Duration>,
    /// The store has reached its share.
    is_full: bool,
    folders: usize,
    files: usize,
}

struct Root {
    set: SetId,
    at: Location,
    bucket: ThumbBucket,
    /// Hidden folders are shown.
    hidden: bool,
    /// The folders in the one above, once they are known.
    siblings: Option<Vec<Location>>,
    /// Something was found to do since the last round has ended.
    is_open: bool,
}

struct Running {
    id: JobId,
    slot: usize,
    target: Target,
    cancel: Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Amount {
    /// As many as fit on the screen.
    First,
    All,
}

#[derive(Clone, Debug, PartialEq)]
struct Target {
    at: Location,
    what: What,
    rest: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    /// The set that is on screen, from this position on.
    Open(SetId, usize),
    Folder(Amount),
    /// Which folders are in it.
    Siblings,
    /// One of the settings, with the levels below it that are read too.
    Place(u8),
}

impl What {
    fn amount(self) -> Amount {
        match self {
            Self::Folder(amount) => amount,
            _ => Amount::All,
        }
    }
}

/// One folder for a thread that stands back.
pub(crate) struct IndexJob {
    pub id: JobId,
    at: Location,
    /// Of the open folder. The others are listed.
    set: Option<Arc<SetSnapshot>>,
    from: usize,
    most: usize,
    bucket: ThumbBucket,
    hidden: bool,
    /// The user has named it, so it may lie on any disk.
    is_named: bool,
    on_battery: bool,
    folders: Folders,
    kinds: ThumbKinds,
    media: Option<Arc<dyn MediaThumbs>>,
    store: Arc<dyn ThumbStore>,
    host: IndexHost,
    gpu: Gpu,
    hopeless: Arc<Hopeless>,
    report: Arc<Report>,
    cancel: Cancel,
}

pub(crate) struct IndexDone {
    pub job: JobId,
    end: End,
    made: usize,
    /// Those inside, the newest first.
    folders: Vec<Location>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum End {
    Complete,
    /// Goes on later.
    Stopped,
    /// The computer needs its power or its memory.
    Busy,
    /// The store has reached its share.
    Full,
}

impl IndexDone {
    pub fn crashed(job: JobId) -> Self {
        Self {
            job,
            // It would crash again.
            end: End::Complete,
            made: 0,
            folders: Vec::new(),
        }
    }
}

/// Comes forward while the store is in use: others wait for its locks.
struct Forward {
    store: Arc<dyn ThumbStore>,
    background: fn(bool),
}

impl Forward {
    fn with<T>(&self, work: impl FnOnce(&dyn ThumbStore) -> T) -> T {
        let _forward = Turned::to(self.background, false);
        work(&*self.store)
    }
}

impl ThumbStore for Forward {
    fn get(&self, file: &Location, version: &Version, tier: Tier) -> Option<StoredThumb> {
        self.with(|store| store.get(file, version, tier))
    }

    fn put(&self, file: &Location, version: &Version, thumb: &NewThumb<'_>) {
        self.with(|store| store.put(file, version, thumb));
    }

    fn put_nothing(&self, file: &Location, version: &Version) {
        self.with(|store| store.put_nothing(file, version));
    }

    fn has_nothing(&self, file: &Location, version: &Version) -> bool {
        self.with(|store| store.has_nothing(file, version))
    }

    fn tidy(&self, folder: &Location) {
        // It lists the folder, and nobody waits for that.
        self.store.tidy(folder);
    }

    fn known(&self, folder: &Location) -> Option<KnownFolder> {
        self.with(|store| store.known(folder))
    }

    fn has_room(&self) -> bool {
        self.with(|store| store.has_room())
    }
}

/// Goes back when it is dropped, also after a panic.
struct Turned(fn(bool), bool);

impl Turned {
    fn to(background: fn(bool), on: bool) -> Self {
        background(on);
        Self(background, on)
    }
}

impl Drop for Turned {
    fn drop(&mut self) {
        (self.0)(!self.1);
    }
}

impl Core {
    pub(crate) fn set_index_rules(&mut self, rules: IndexRules) {
        let index = &mut self.index;
        if index.rules.as_ref() == Some(&rules) {
            return;
        }
        let old = index.rules.replace(rules);
        let new = index.rules.as_ref();
        // Another recent folder is no reason to begin again.
        let rest = |rules: &IndexRules| IndexRules {
            places: Vec::new(),
            ..rules.clone()
        };
        if old.as_ref().map(rest) == new.map(rest) {
            return;
        }
        index.places.clear();
        index.places_at = None;
        index.waits = None;
        self.stop_index();
    }

    pub(crate) fn set_index_host(&mut self, host: IndexHost) {
        self.index.host = Some(host);
    }

    /// The user does something, so everything stops until he rests.
    pub(crate) fn acted(&mut self, now: Duration) {
        self.index.acted = now;
        self.stop_index();
    }

    /// Other files have a thumbnail now, so all folders are looked at again.
    pub(crate) fn index_all_again(&mut self) {
        self.index.done.clear();
        self.stop_index();
    }

    pub(crate) fn stop_index(&self) {
        for job in &self.index.running {
            job.cancel.cancel();
        }
    }

    /// Something in these folders is different, so they are read again in their turn. For the
    /// watcher.
    pub(crate) fn index_again(&mut self, folders: &[Location]) {
        let index = &mut self.index;
        index.done.retain(|(at, _), _| !folders.contains(at));
        if let Some(root) = &mut index.root
            && let Some(above) = above(&root.at)
            && folders.contains(&above)
        {
            root.siblings = None;
        }
    }

    pub(crate) fn index_done(&mut self, now: Duration, done: IndexDone) {
        let index = &mut self.index;
        let Some(at) = index.running.iter().position(|job| job.id == done.job) else {
            return;
        };
        let job = index.running.swap_remove(at);
        index.files += done.made;
        let bucket = index.root.as_ref().map(|root| root.bucket);
        match done.end {
            End::Complete => {
                index.folders += 1;
                if let (Some(bucket), true) = (bucket, job.target.what != What::Siblings) {
                    let amount = job.target.what.amount();
                    let place = (job.target.at.clone(), bucket);
                    index.done.insert(place, (amount, now));
                }
            }
            End::Stopped => {}
            End::Busy => index.waits = Some(now + NO_POWER),
            End::Full => index.is_full = true,
        }
        match job.target.what {
            What::Siblings if done.end == End::Complete => {
                if let Some(root) = &mut index.root
                    && above(&root.at).as_ref() == Some(&job.target.at)
                {
                    let own = root.at.clone();
                    let others = done.folders.into_iter().filter(|at| *at != own);
                    root.siblings = Some(others.take(SIBLINGS).collect());
                }
            }
            What::Place(below) if done.end != End::Complete => {
                index.places.push_front((job.target.at.clone(), below));
            }
            What::Place(below) if below > 0 => {
                let folders = done.folders.into_iter().map(|at| (at, below - 1));
                index.places.extend(folders.take(ROUND_FOLDERS));
            }
            _ => {}
        }
        if done.made > 0 {
            self.look_at_index_again(&job.target.at);
        }
    }

    /// An open folder has more thumbnails in the store than when it was opened.
    fn look_at_index_again(&mut self, at: &Location) {
        let Some(store) = &self.thumbs.store else {
            return;
        };
        for (id, set) in &self.sets {
            if matches!(&set.source, ListSource::Folder(folder) if folder == at)
                && !set.is_opening()
            {
                self.out.known.push((*id, at.clone(), Arc::clone(store)));
            }
        }
    }

    /// Nothing is made for the screen, and the user has let go.
    fn rests(&self) -> bool {
        let moves = |view: &crate::core::View| {
            let nav = view.demand.nav;
            view.demand.media_playing || nav.held || nav.items_per_second > 0.0
        };
        let browses = |view: &crate::core::View| view.demand.mode == DemandMode::Browser;
        !self.is_decoding()
            // Reads from the store come from this work too, and are over in a moment.
            && self.thumbs.running.iter().all(|job| job.pace == Pace::Stored)
            && !self.sets.values().any(|set| set.is_listing())
            && !self.views.iter().any(moves)
            && (self.thumbs.is_calm || !self.views.iter().any(browses))
    }

    /// Starts or stops work. Comes last in each step, when it is known what the screen needs.
    pub(crate) fn look_ahead(&mut self, now: Duration) {
        if self.index.rules.is_none() || self.index.host.is_none() {
            return;
        }
        if !self.rests() {
            // The end of that work comes back here.
            self.acted(now);
            return;
        }
        self.find_root(now);
        while let Some(target) = self.next_target(now) {
            let index = &self.index;
            if index.running.iter().any(|job| job.cancel.is_cancelled()) {
                // They end in a moment and are asked again.
                break;
            }
            let rest = match index.running.len() {
                0 => target.rest,
                1 => DEEP_REST,
                _ => break,
            };
            let start = (index.acted + rest).max(index.waits.unwrap_or_default());
            if start > now {
                self.wake_at(start);
                break;
            }
            if !self.start_index(target) {
                break;
            }
        }
        let is_idle = self.index.running.is_empty() && self.next_target(now).is_none();
        let index = &mut self.index;
        index
            .report
            .running
            .store(index.running.len(), Ordering::Relaxed);
        if let Some(root) = &mut index.root
            && is_idle
            && std::mem::take(&mut root.is_open)
        {
            index.report.rounds.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The folder that the browser shows.
    fn find_root(&mut self, now: Duration) {
        let browser = self
            .views
            .iter()
            .rfind(|view| view.demand.mode == DemandMode::Browser);
        let Some(range) = browser.and_then(|view| view.demand.visible.first()) else {
            return;
        };
        let Some(set) = self.sets.get(&range.set) else {
            return;
        };
        let ListSource::Folder(at) = &set.source else {
            return;
        };
        // The largest size is left for the visit.
        let bucket = range.bucket.min(ThumbBucket::Px320);
        let index = &mut self.index;
        let is_known = index.root.as_ref().is_some_and(|root| {
            (root.set, root.bucket, &root.at) == (range.set, bucket, at)
                && root.hidden == set.view.hidden
        });
        if is_known || at.member.is_some() {
            return;
        }
        index.root = Some(Root {
            set: range.set,
            at: at.clone(),
            bucket,
            hidden: set.view.hidden,
            siblings: None,
            is_open: true,
        });
        (index.folders, index.files, index.is_full) = (0, 0, false);
        index.done.retain(|_, (_, since)| now < *since + FRESH);
        self.fill_places(now);
    }

    /// The folders of the settings, when the last ones are read and that is a while ago.
    fn fill_places(&mut self, now: Duration) {
        let index = &mut self.index;
        let Some(rules) = &index.rules else { return };
        let is_new = index.places_at.is_none_or(|since| now >= since + FRESH);
        if rules.scope != IndexScope::Places || !index.places.is_empty() || !is_new {
            return;
        }
        index.places_at = Some(now);
        let named = rules.folders.iter().map(|folder| (folder, LEVELS));
        let places = rules.places.iter().map(|folder| (folder, 0));
        for (folder, below) in places.chain(named) {
            if let Some(at) = locate(&*self.outside, folder) {
                index.places.push_back((at, below));
            }
        }
    }

    /// Folders of a server are read only when the user has named them, and only while one of the
    /// same server is open, so that nobody is asked for a password.
    fn may_index(&self, at: &Location) -> bool {
        let private = self.index.rules.iter().flat_map(|rules| &rules.private);
        for folder in private {
            if locate(&*self.outside, folder).is_some_and(|folder| is_in(&folder, at)) {
                return false;
            }
        }
        if at.place == PlaceId::LOCAL {
            return at.member.is_none();
        }
        let is_open = |set: &crate::core::Set| match &set.source {
            ListSource::Folder(folder) => folder.place == at.place && !set.is_opening(),
            ListSource::Files(_) => false,
        };
        self.is_named(at) && self.sets.values().any(is_open)
    }

    /// One of the folders of the settings, or below it.
    fn is_named(&self, at: &Location) -> bool {
        let Some(rules) = &self.index.rules else {
            return false;
        };
        rules.scope == IndexScope::Places
            && rules.folders.iter().any(|folder| {
                locate(&*self.outside, folder).is_some_and(|folder| is_in(&folder, at))
            })
    }

    /// The most useful folder that is not ready.
    fn next_target(&mut self, now: Duration) -> Option<Target> {
        let index = &self.index;
        let scope = index.rules.as_ref()?.scope;
        let root = index.root.as_ref()?;
        self.thumbs.store.as_ref()?;
        if index.is_full || index.folders >= ROUND_FOLDERS || index.files >= ROUND_FILES {
            return None;
        }
        let is_free = |at: &Location, amount: Amount| {
            let done = index.done.get(&(at.clone(), root.bucket));
            let is_done = done.is_some_and(|(done, _)| *done >= amount);
            !is_done && !index.running.iter().any(|job| job.target.at == *at)
        };
        let set = self.sets.get(&root.set);
        let shown = || {
            let views = self.views.iter().flat_map(|view| &view.demand.visible);
            views.filter(|range| range.set == root.set)
        };
        if let Some(set) = set
            && root.at.place == PlaceId::LOCAL
            && self.may_index(&root.at)
            && is_free(&root.at, Amount::All)
        {
            let from = shown().next().map_or(0, |range| range.items.start);
            return Some(Target {
                at: root.at.clone(),
                what: What::Open(set.snapshot.id, from),
                rest: REST,
            });
        }
        if scope == IndexScope::Folder {
            return None;
        }
        let inside: Vec<Location> = set.map_or(Vec::new(), |set| {
            let snapshot = &set.snapshot;
            let items = shown().flat_map(|range| range.items.clone());
            let items = items.filter_map(|at| snapshot.item_at(at));
            let folders = items.filter_map(|item| {
                let row = snapshot.row(item)?;
                let absent = EntryFlags::PLACEHOLDER | EntryFlags::DELETED;
                let is_folder = row.kind == MediaKind::Folder && !row.flags.intersects(absent);
                is_folder.then(|| snapshot.store.location(item.slot))?
            });
            folders.collect()
        });
        for amount in [Amount::First, Amount::All] {
            for at in &inside {
                if is_free(at, amount) && self.may_index(at) {
                    return Some(Target {
                        at: at.clone(),
                        what: What::Folder(amount),
                        rest: REST,
                    });
                }
            }
        }
        if let Some(above) = above(&root.at).filter(|above| self.may_index(above)) {
            let target = |at: &Location, what| Target {
                at: at.clone(),
                what,
                rest: LONG_REST,
            };
            match &root.siblings {
                None if index.running.iter().all(|job| job.target.at != above) => {
                    return Some(target(&above, What::Siblings));
                }
                // The next step knows more.
                None => return None,
                Some(siblings) => {
                    let mut siblings = siblings.iter();
                    if let Some(at) = siblings.find(|at| is_free(at, Amount::All)) {
                        return Some(target(at, What::Folder(Amount::All)));
                    }
                    if is_free(&above, Amount::All) {
                        return Some(target(&above, What::Folder(Amount::All)));
                    }
                }
            }
        }
        while let Some((at, below)) = self.index.places.front().cloned() {
            let index = &self.index;
            if index.running.iter().any(|job| job.target.at == at) {
                return None;
            }
            let bucket = index.root.as_ref()?.bucket;
            let is_done = index.done.contains_key(&(at.clone(), bucket));
            // One with folders below it has to say which.
            if self.may_index(&at) && (below > 0 || !is_done) {
                return Some(Target {
                    at,
                    what: What::Place(below),
                    rest: LONG_REST,
                });
            }
            self.index.places.pop_front();
        }
        self.fill_places(now);
        None
    }

    fn start_index(&mut self, target: Target) -> bool {
        let id = JobId(self.next_id());
        let is_named = self.is_named(&target.at);
        if let What::Place(_) = target.what {
            self.index.places.pop_front();
        }
        let index = &self.index;
        let (Some(rules), Some(host), Some(root)) = (&index.rules, index.host, &index.root) else {
            return false;
        };
        let (Some(gpu), Some(store)) = (self.gpu.clone(), self.thumbs.store.clone()) else {
            return false;
        };
        let slot = (0..).find(|slot| index.running.iter().all(|job| job.slot != *slot));
        let Some(slot) = slot else { return false };
        let shown = self.views.iter().flat_map(|view| &view.demand.visible);
        let screen = shown.map(|range| range.items.len()).max().unwrap_or(0);
        let (set, from, most) = match target.what {
            What::Open(set, from) => {
                let set = self.sets.get(&set).map(|set| Arc::clone(&set.snapshot));
                (set, from, MOST_OPEN)
            }
            // The rows of the next screen are asked for too.
            What::Folder(Amount::First) => (None, 0, (2 * screen).clamp(24, 200)),
            What::Siblings => (None, 0, 0),
            _ => (None, 0, MOST),
        };
        let cancel = Cancel::new();
        let job = IndexJob {
            id,
            at: target.at.clone(),
            set,
            from,
            most,
            bucket: root.bucket,
            hidden: root.hidden,
            is_named,
            on_battery: rules.on_battery,
            folders: self.thumbs.folders,
            kinds: self.thumbs.kinds,
            media: self.thumbs.media.clone(),
            store: Arc::new(Forward {
                store,
                background: host.background,
            }),
            host,
            gpu,
            hopeless: Arc::clone(&index.hopeless),
            report: Arc::clone(&index.report),
            cancel: cancel.clone(),
        };
        self.out.index.push((slot, job));
        if let Some(root) = &mut self.index.root {
            root.is_open = true;
        }
        self.index.running.push(Running {
            id,
            slot,
            target,
            cancel,
        });
        true
    }
}

fn locate(outside: &dyn crate::job::Outside, folder: &str) -> Option<Location> {
    if crate::is_remote_url(folder) {
        return outside.resolve(folder).ok();
    }
    Some(Location {
        place: PlaceId::LOCAL,
        path: VPath::local(folder),
        member: None,
    })
}

/// The folder that has this one.
fn above(at: &Location) -> Option<Location> {
    let path = match at.path.as_local() {
        Some(path) => VPath::local(path.parent().filter(|path| !path.as_os_str().is_empty())?),
        None => {
            let path = tidy(at.path.as_bytes());
            let cut = path.iter().rposition(|byte| *byte == b'/')?;
            VPath::remote(&path[..cut.max(1)])
        }
    };
    Some(Location { path, ..at.clone() })
}

fn tidy(path: &[u8]) -> &[u8] {
    path.strip_suffix(b"/").unwrap_or(path)
}

fn is_in(folder: &Location, at: &Location) -> bool {
    if folder.place != at.place {
        return false;
    }
    match (folder.path.as_local(), at.path.as_local()) {
        (Some(folder), Some(at)) => at.starts_with(folder),
        (None, None) => {
            let rest = at
                .path
                .as_bytes()
                .strip_prefix(tidy(folder.path.as_bytes()));
            rest.is_some_and(|rest| rest.is_empty() || rest[0] == b'/')
        }
        _ => false,
    }
}

pub(crate) fn run(job: &IndexJob, bench: &Bench) -> IndexDone {
    let _back = Turned::to(job.host.background, true);
    let mut done = IndexDone {
        job: job.id,
        end: End::Complete,
        made: 0,
        folders: Vec::new(),
    };
    let is_asked = job.set.is_some() || job.is_named;
    if !is_asked
        && let Some(path) = job.at.path.as_local()
        && !(job.host.may_read)(path)
    {
        return done;
    }
    done.end = job.may_go_on(bench);
    if done.end != End::Complete {
        return done;
    }
    let snapshot = match &job.set {
        Some(set) => Arc::clone(set),
        None => match job.list(bench) {
            Some(set) => Arc::new(set),
            None => {
                if job.cancel.is_cancelled() {
                    done.end = End::Stopped;
                }
                return done;
            }
        },
    };
    done.folders = folders_in(&snapshot);
    if job.most > 0 {
        done.end = job.make_all(&snapshot, bench, &mut done.made);
        if done.end == End::Complete {
            job.store.tidy(&job.at);
        }
    }
    done
}

/// The newest first.
fn folders_in(set: &SetSnapshot) -> Vec<Location> {
    let absent = EntryFlags::PLACEHOLDER | EntryFlags::DELETED | EntryFlags::SYMLINK;
    let items = (0..set.len()).filter_map(|at| set.item_at(at));
    let mut folders: Vec<(i64, Location)> = items
        .filter_map(|item| {
            let row = set.row(item)?;
            if row.kind != MediaKind::Folder || row.flags.intersects(absent) {
                return None;
            }
            let date = row.mtime_ns.unwrap_or(i64::MIN);
            Some((date, set.store.location(item.slot)?))
        })
        .collect();
    folders.sort_by_key(|(date, _)| std::cmp::Reverse(*date));
    folders.into_iter().map(|(_, at)| at).collect()
}

impl IndexJob {
    fn may_go_on(&self, bench: &Bench) -> End {
        let has_power = match (self.host.power)() {
            IndexPower::Mains => true,
            IndexPower::Battery(charge) => {
                self.on_battery && charge.is_some_and(|charge| charge > CHARGE)
            }
        };
        if !has_power || bench.is_short_of_memory() {
            End::Busy
        } else if self.most > 0 && !self.store.has_room() {
            End::Full
        } else {
            End::Complete
        }
    }

    fn list(&self, bench: &Bench) -> Option<SetSnapshot> {
        let request = ListRequest {
            set: SetId(0),
            source: ListSource::Folder(self.at.clone()),
            view: FolderView {
                hidden: self.hidden,
                ..FolderView::default()
            },
            known: None,
            visible: OnScreen::default(),
        };
        let mut last = None;
        let publish = &mut |set| last = Some(set);
        let listed = bench.outside.list(&request, &self.cancel, publish);
        if let Err(error) = listed {
            tracing::debug!(%error, folder = ?self.at, "not read ahead");
            return None;
        }
        last
    }

    fn file(&self, location: Location, version: Version, maker: Maker) -> ThumbJob {
        ThumbJob {
            id: self.id,
            location,
            version: Some(version),
            bucket: self.bucket,
            cancel: self.cancel.clone(),
            gpu: self.gpu.clone(),
            store: Some(Arc::clone(&self.store)),
            maker,
        }
    }

    /// Who makes the thumbnail. `None` for a file without one.
    fn maker(&self, location: &Location, kind: MediaKind, by_server: bool) -> Option<Maker> {
        if location.place != PlaceId::LOCAL && location.member.is_none() {
            // Films and folders on servers cost too much for a guess.
            return (is_decoded(kind) && !by_server)
                .then(|| Maker::Server(ServerJob::new(kind, None, None)));
        }
        if is_decoded(kind) {
            return Some(Maker::Decoder);
        }
        let media = self.media.as_ref();
        if kind == MediaKind::Folder {
            return Some(Maker::Folder(self.folders.job(location, media)?));
        }
        folder::media_for(media, location, kind)
    }

    fn make_all(&self, set: &SetSnapshot, bench: &Bench, made: &mut usize) -> End {
        let known = self.store.known(&self.at);
        let known = known.map(|folder| KnownSet::new(self.at.clone(), folder));
        let by_server =
            self.at.place != PlaceId::LOCAL && bench.outside.has_server_thumbs(self.at.place);
        let mut for_server = Vec::new();
        let mut looked = Instant::now();
        let mut failed = 0;
        let from = self.from.min(set.len());
        let places = (from..set.len()).chain((0..from).rev()).take(self.most);
        for item in places.filter_map(|at| set.item_at(at)) {
            if self.cancel.is_cancelled() {
                return End::Stopped;
            }
            if looked.elapsed() > LOOK {
                looked = Instant::now();
                match self.may_go_on(bench) {
                    End::Complete => {}
                    end => return end,
                }
            }
            let absent = EntryFlags::PLACEHOLDER | EntryFlags::DELETED;
            let Some(row) = set.row(item).filter(|row| !row.flags.intersects(absent)) else {
                continue;
            };
            if !self.kinds.has(row.kind) {
                continue;
            }
            let is_folder = row.kind == MediaKind::Folder;
            // The version of a folder is made by its job.
            let version = set.store.version(item.slot);
            let version = version.filter(|version| is_folder || is_exact(version));
            let (Some(location), Some(version)) = (set.store.location(item.slot), version) else {
                continue;
            };
            let is_known = known
                .as_ref()
                .is_some_and(|k| k.has(set, item, self.bucket));
            let file = (location, version);
            if is_known || self.hopeless.has(&file) {
                continue;
            }
            if by_server {
                if row.kind == MediaKind::Image {
                    for_server.push(file);
                }
                if for_server.len() == BATCH {
                    self.ask_server(std::mem::take(&mut for_server), bench, made);
                }
                continue;
            }
            let Some(maker) = self.maker(&file.0, row.kind, by_server) else {
                continue;
            };
            let job = self.file(file.0.clone(), file.1.clone(), maker);
            if trace::is_on() {
                let name = file.0.path.to_string_lossy().into();
                trace::set_subject(Some(name));
            }
            let mut span = trace::span(Stage::Thumb);
            match job.prepare(bench) {
                Ok(is_new) => {
                    failed = 0;
                    self.count(usize::from(is_new), made);
                }
                Err(DecodeError::Cancelled) => {
                    span.fail(&"cancelled");
                    return End::Stopped;
                }
                Err(error) => {
                    span.fail(&error);
                    tracing::debug!(%error, location = ?file.0, "no thumbnail ahead");
                    self.hopeless.add(file);
                    failed += 1;
                    if failed == GIVE_UP && self.at.place != PlaceId::LOCAL {
                        // The server is gone, or it does not like this.
                        return End::Complete;
                    }
                }
            }
        }
        if !for_server.is_empty() {
            self.ask_server(for_server, bench, made);
        }
        if self.cancel.is_cancelled() {
            return End::Stopped;
        }
        End::Complete
    }

    fn count(&self, new: usize, made: &mut usize) {
        *made += new;
        self.report.made.fetch_add(new as u64, Ordering::Relaxed);
    }

    /// One request for many, on the connection that also fetches the later screens of a grid.
    fn ask_server(&self, files: Vec<(Location, Version)>, bench: &Bench, made: &mut usize) {
        let count = files.len();
        let maker = Maker::Ahead(Vec::new());
        let job = self.file(self.at.clone(), Version::default(), maker);
        match net_lane::run_ahead(&job, &files, bench) {
            Ok(()) => self.count(count, made),
            Err(error) => tracing::debug!(%error, "the server sends no thumbnails ahead"),
        }
    }
}

#[cfg(test)]
mod tests;
