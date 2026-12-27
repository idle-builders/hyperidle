//! The small look at a review's page (Thread.tsx `Thumb`): one still picture taken in the
//! sealed web view. Each lands in its own `Pixels`, so the list is not drawn again for it.
use crate::inline_page;
use rune::{El, Pixels, el};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
};

/// app.css `.review-thumb-frame`: the page is laid out in a window this high.
#[cfg(target_os = "macos")]
const PAGE_HEIGHT: f64 = 600.;
/// app.css `.review-thumb`: how much of its top shows.
const SHOWN: f32 = 100.;
/// Pictures are taken of what is this close to the window, in points above and below its top.
const NEAR: (f32, f32) = (-1000., 2000.);
/// How many pictures are kept, about 1 MB each. One dropped is taken again when it comes near.
const KEPT: usize = 24;

pub(super) type Taken = Option<(u32, u32, Vec<u8>)>;
type Done = Box<dyn FnOnce(Taken)>;

/// A review and its page.
type Key = (String, String);

#[derive(Default)]
struct Slot {
    picture: Pixels,
    /// The width of the card, and the width a picture was last asked for.
    width: u32,
    asked: u32,
    taking: bool,
}

pub struct Thumbs {
    slots: RefCell<HashMap<Key, Slot>>,
    /// The slots with a picture, the oldest first.
    kept: RefCell<VecDeque<Key>>,
    /// How often they were let go of. A preview says where it is only once unless it moves, so one
    /// that comes back is a new element that says it again.
    cleared: Cell<u32>,
    /// Pictures a page at a width.
    take: fn(String, u32, Done),
}

impl Default for Thumbs {
    fn default() -> Self {
        Self::new(take)
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Thumbs {
    pub(super) fn new(take: fn(String, u32, Done)) -> Self {
        Self {
            slots: Default::default(),
            kept: Default::default(),
            cleared: Default::default(),
            take,
        }
    }

    /// How many times thumbnails were cleared; memoised lists include this so cleared thumbs remount.
    pub fn generation(&self) -> u32 {
        self.cleared.get()
    }

    /// Lets go of every picture, also where a list drawn earlier still holds its place.
    pub fn clear(&self) {
        self.cleared.set(self.cleared.get() + 1);
        let mut slots = self.slots.borrow_mut();
        for key in self.kept.take() {
            blank(&mut slots, &key);
        }
    }

    /// The preview of the review `id`, as wide as its card.
    pub fn thumb(self: &Rc<Self>, id: &str, url: &str) -> El {
        let key = (id.to_owned(), url.to_owned());
        let picture = self.picture(&key);
        let thumbs = Rc::downgrade(self);
        el().key(format!("thumb-{id}-{}", self.cleared.get()))
            .w_full()
            .h(SHOWN)
            .pixels(&picture)
            .on_layout_any(move |[_, y, width, _], tx| {
                tx.live_only();
                if y > NEAR.0
                    && y < NEAR.1
                    && let Some(thumbs) = thumbs.upgrade()
                {
                    thumbs.want(&key, width.round() as u32);
                }
            })
    }

    pub(super) fn picture(&self, key: &Key) -> Pixels {
        let mut slots = self.slots.borrow_mut();
        slots.entry(key.clone()).or_default().picture.clone()
    }

    /// Asks for the picture at this width, once. A page that gave none is asked again only at
    /// another width.
    pub(super) fn want(self: &Rc<Self>, key: &Key, width: u32) {
        {
            let mut slots = self.slots.borrow_mut();
            let slot = slots.entry(key.clone()).or_default();
            slot.width = width;
            if slot.taking || slot.asked == width || width == 0 {
                return;
            }
            slot.asked = width;
            slot.taking = true;
        }
        // Only a page carried in the review itself is shown: the seal lets nothing be fetched.
        let Some(html) = inline_page::page("preview", &key.1) else {
            return self.taken(key, None);
        };
        let (thumbs, key) = (Rc::downgrade(self), key.clone());
        let done = move |picture| {
            if let Some(thumbs) = thumbs.upgrade() {
                thumbs.taken(&key, picture);
            }
        };
        (self.take)(html, width, Box::new(done));
    }

    fn taken(self: &Rc<Self>, key: &Key, picture: Taken) {
        let width = {
            let mut slots = self.slots.borrow_mut();
            let slot = slots.entry(key.clone()).or_default();
            slot.taking = false;
            let width = slot.width;
            if let Some((w, h, rgba)) = picture {
                slot.picture.set(w, h, rgba);
                let mut kept = self.kept.borrow_mut();
                kept.retain(|k| k != key);
                kept.push_back(key.clone());
                if kept.len() > KEPT
                    && let Some(oldest) = kept.pop_front()
                {
                    blank(&mut slots, &oldest);
                }
            }
            width
        };
        // The window was resized meanwhile.
        self.want(key, width);
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        let size = |slot: &Slot| {
            let (w, h) = slot.picture.size();
            w as usize * h as usize * 4
        };
        self.slots.borrow().values().map(size).sum()
    }
}

fn blank(slots: &mut HashMap<Key, Slot>, key: &Key) {
    if let Some(slot) = slots.get_mut(key) {
        slot.picture.set(0, 0, Vec::new());
        slot.asked = 0;
    }
}

#[cfg(target_os = "macos")]
fn take(html: String, width: u32, done: Done) {
    let size = (f64::from(width), PAGE_HEIGHT);
    hyperidle_viewer::still(html, size, f64::from(SHOWN), |picture| {
        done(picture.map(|p| (p.width, p.height, p.rgba)))
    });
    // A run without a window has no loop that would take the picture.
    if rune::is_headless() {
        hyperidle_viewer::finish_stills();
    }
}

#[cfg(not(target_os = "macos"))]
fn take(_: String, _: u32, done: Done) {
    done(None)
}
