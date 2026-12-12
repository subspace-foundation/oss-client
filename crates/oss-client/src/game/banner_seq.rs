//! Animated banners (spec page `banners`): a player's banner as a sequence of
//! 12×8 frames, each shown for the sequence's hold, on this client's own clock.
//!
//! Frame 0 is the classic banner, so a place that draws a still banner draws
//! frame 0 of a sequence, and a player without one draws as before. This
//! module keeps the sequences the zone sent, the zone's and the player's
//! options, and decides which frame each place shows: it draws nothing itself.

use std::collections::BTreeMap;

use oss_session::BANNER_BYTES;

/// One frame: a classic banner's 96 palette indices.
pub type Frame = [u8; BANNER_BYTES];

/// The most frames a sequence has.
pub const MAX_FRAMES: usize = 16;

/// The shortest and longest hold, in 10 ms units.
pub const HOLD_RANGE: std::ops::RangeInclusive<u8> = 10..=255;

/// Your banner's hold when the settings file doesn't say: 0.3 s a frame.
pub const DEFAULT_HOLD: u8 = 30;

/// The most banners animated on screen at once; the rest show frame 0.
pub const ANIMATED_BUDGET: usize = 64;

/// A player's banner as frames and a hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    /// How long each frame shows, in 10 ms units ([`HOLD_RANGE`]).
    pub hold: u8,
    /// 1 to [`MAX_FRAMES`] frames; frame 0 is the classic banner.
    pub frames: Vec<Frame>,
}

impl Sequence {
    /// A sequence, if `hold` and the frame count are in range.
    pub fn new(hold: u8, frames: Vec<Frame>) -> Option<Self> {
        (HOLD_RANGE.contains(&hold) && (1..=MAX_FRAMES).contains(&frames.len()))
            .then_some(Self { hold, frames })
    }

    /// The frame shown at `t_ms` on this client's clock ([`frame_at`]).
    pub fn at(&self, t_ms: u64) -> &Frame {
        &self.frames[frame_at(self.hold, self.frames.len(), t_ms)]
    }
}

/// The frame shown at `t_ms`: `floor(t / (hold × 10)) mod count`. A count of
/// 0 or a hold of 0 shows frame 0.
pub fn frame_at(hold: u8, count: usize, t_ms: u64) -> usize {
    if count == 0 || hold == 0 {
        return 0;
    }
    ((t_ms / (u64::from(hold) * 10)) % count as u64) as usize
}

/// Whether a zone's copy of your sequence (`hold`, `frames`) is yours: the
/// same, or its first frames when the zone keeps fewer than you sent (its
/// `MaxFrames`, spec page `banners`).
pub fn holds(own: &Sequence, hold: u8, frames: &[Frame]) -> bool {
    hold == own.hold && !frames.is_empty() && own.frames.starts_with(frames)
}

/// The sequence to draw for what the zone says a player shows: their
/// frames; a pack's banner, looked up by `pack(pack_idx, banner_id)`, unless
/// cosmetics are `hidden`; otherwise none, so their classic banner shows
/// (form 0, a pack that is not here, or cosmetics hidden).
pub fn resolve<'a>(
    shown: Option<&oss_proto::ext::banners::Shown>,
    hidden: bool,
    pack: impl Fn(u16, u16) -> Option<(u8, &'a [Frame])>,
) -> Option<Sequence> {
    use oss_proto::ext::banners::Shown;
    match shown {
        Some(Shown::Frames { hold, frames }) => Sequence::new(*hold, frames.clone()),
        Some(Shown::Pack {
            pack_idx,
            banner_id,
        }) if !hidden => pack(u16::from(*pack_idx), *banner_id)
            .and_then(|(hold, frames)| Sequence::new(hold, frames.to_vec())),
        _ => None,
    }
}

/// Whether to send your sequence to the zone (`BANNER_SEQ_SET`), given what
/// it sent back for you (`shown`) and its options: not when it sends no
/// sequences, and not when it holds yours already or you wear one of its
/// banners.
pub fn should_offer(
    own: &Sequence,
    shown: Option<&oss_proto::ext::banners::Shown>,
    options: Option<oss_proto::ext::banners::Options>,
) -> bool {
    use oss_proto::ext::banners::Shown;
    if options.is_some_and(|o| !o.animated) {
        return false;
    }
    match shown {
        Some(Shown::Frames { hold, frames }) => !holds(own, *hold, frames),
        Some(Shown::Pack { .. }) => false,
        Some(Shown::None) | None => true,
    }
}

/// How many frames the zone shows of your sequence when it cut it to its
/// `MaxFrames`; `None` when it shows all of it, or something else.
pub fn cut_to(own: &Sequence, shown: Option<&oss_proto::ext::banners::Shown>) -> Option<usize> {
    match shown {
        Some(oss_proto::ext::banners::Shown::Frames { hold, frames })
            if frames.len() < own.frames.len() && holds(own, *hold, frames) =>
        {
            Some(frames.len())
        }
        _ => None,
    }
}

/// What the zone allows in this arena (the spec's form 3). Until it arrives,
/// banners show only in the player list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneOptions {
    /// The zone sends sequences at all.
    pub animated: bool,
    /// Banners in chat.
    pub chat: bool,
    /// Banners after name tags.
    pub over_ship: bool,
    /// The most frames a sequence may have here.
    pub max_frames: u8,
}

/// The player's own banner options (Settings, Display).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerOptions {
    /// "Animate banners": off shows frame 0 everywhere.
    pub animate: bool,
    /// "Banners in chat", within what the arena allows.
    pub chat: bool,
    /// "Banners over ships", within what the arena allows.
    pub over_ship: bool,
}

impl Default for PlayerOptions {
    fn default() -> Self {
        Self {
            animate: !reduced_motion(),
            chat: true,
            over_ship: true,
        }
    }
}

/// Whether the system asks for reduced motion. Only the browser build can
/// tell (`prefers-reduced-motion`); elsewhere this is `false` and the player
/// turns "Animate banners" off themselves.
/// Asked once and remembered: the answer is read every frame.
pub fn reduced_motion() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        #[cfg(target_arch = "wasm32")]
        {
            crate::web::reduced_motion()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            false
        }
    })
}

impl PlayerOptions {
    /// The options a settings file's `[display]` asks for.
    pub fn from_display(d: &crate::config::Display) -> Self {
        Self {
            animate: d.animate_banners.unwrap_or_else(|| !reduced_motion()),
            chat: d.chat_banners,
            over_ship: d.ship_banners,
        }
    }
}

/// Where a banner is drawn, in the budget's order: name tags first, then the
/// list, then chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// After a ship's `name(bounty)` tag.
    OverShip,
    /// The player list's banner place.
    List,
    /// Before a name in chat.
    Chat,
}

/// The sequences the zone sent this arena, and the options that decide where
/// and how they show.
#[derive(Debug, Default)]
pub struct Banners {
    sequences: BTreeMap<i16, Sequence>,
    zone: Option<ZoneOptions>,
    /// The player's options.
    pub player: PlayerOptions,
    /// Animated this frame, by place and player; rebuilt by [`Banners::plan`].
    animated: std::collections::HashSet<(Place, i16)>,
    /// The banners drawn this frame ([`Banners::want`]), planned for the
    /// next by [`Banners::end_frame`]: one frame late, which nobody sees.
    wanted: std::cell::RefCell<Vec<(Place, i16, f32)>>,
}

impl Banners {
    /// Keeps `pid`'s sequence, or forgets it with `None` (the spec's form 0).
    pub fn set(&mut self, pid: i16, seq: Option<Sequence>) {
        match seq {
            Some(s) => {
                self.sequences.insert(pid, s);
            }
            None => {
                self.sequences.remove(&pid);
            }
        }
    }

    /// `pid`'s sequence, if the zone sent one.
    #[cfg(test)]
    pub fn get(&self, pid: i16) -> Option<&Sequence> {
        self.sequences.get(&pid)
    }

    /// The zone's options for this arena (form 3).
    pub fn set_zone(&mut self, options: ZoneOptions) {
        self.zone = Some(options);
    }

    /// A new arena: its sequences and options are yet to come.
    pub fn clear(&mut self) {
        self.sequences.clear();
        self.zone = None;
        self.animated.clear();
    }

    /// Every player with a sequence.
    pub fn pids(&self) -> impl Iterator<Item = i16> + '_ {
        self.sequences.keys().copied()
    }

    /// A player left.
    pub fn remove(&mut self, pid: i16) {
        self.sequences.remove(&pid);
    }

    /// Whether banners show at `place` at all: the list always; chat and over
    /// ships only once the zone's options came, and only where both the zone
    /// and the player allow them.
    pub fn shows(&self, place: Place) -> bool {
        match (place, self.zone) {
            (Place::List, _) => true,
            (_, None) => false,
            (Place::Chat, Some(z)) => z.chat && self.player.chat,
            (Place::OverShip, Some(z)) => z.over_ship && self.player.over_ship,
        }
    }

    /// Chooses which banners animate this frame. `wanted` is every banner
    /// about to be drawn, with its place and, for name tags, its distance
    /// from the camera; at most [`ANIMATED_BUDGET`] of those with more than
    /// one frame are animated, nearest name tags first, then the list, then
    /// chat. A banner off screen is never in `wanted`, so it costs nothing.
    pub fn plan(&mut self, wanted: &[(Place, i16, f32)]) {
        self.animated.clear();
        if !self.player.animate {
            return;
        }
        let mut moving: Vec<&(Place, i16, f32)> = wanted
            .iter()
            .filter(|(_, pid, _)| self.sequences.get(pid).is_some_and(|s| s.frames.len() > 1))
            .collect();
        moving.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.total_cmp(&b.2)));
        for &&(place, pid, _) in moving.iter() {
            if self.animated.len() == ANIMATED_BUDGET {
                break;
            }
            self.animated.insert((place, pid));
        }
    }

    /// Notes a banner drawn this frame, at `place`, `dist` from the camera
    /// (0 outside the world).
    pub fn want(&self, place: Place, pid: i16, dist: f32) {
        self.wanted.borrow_mut().push((place, pid, dist));
    }

    /// Plans the next frame from the banners drawn in this one.
    pub fn end_frame(&mut self) {
        let wanted = std::mem::take(self.wanted.get_mut());
        self.plan(&wanted);
        *self.wanted.get_mut() = wanted;
        self.wanted.get_mut().clear();
    }

    /// The frame to draw for `pid` at `place` at `t_ms`: the sequence's
    /// frame when it is animated there, its frame 0 otherwise, and `classic`
    /// (the core banner) when the zone sent no sequence.
    pub fn frame<'a>(
        &'a self,
        place: Place,
        pid: i16,
        classic: Option<&'a Frame>,
        t_ms: u64,
    ) -> Option<&'a Frame> {
        match self.sequences.get(&pid) {
            Some(seq) if self.animated.contains(&(place, pid)) => Some(seq.at(t_ms)),
            Some(seq) => Some(&seq.frames[0]),
            None => classic,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: u8) -> Frame {
        [v; BANNER_BYTES]
    }

    /// Your sequence goes to a zone that sends sequences unless it already
    /// holds it, cut or not, or you wear one of its banners; a cut copy
    /// says how many frames show.
    #[test]
    fn your_sequence_is_offered_only_where_the_zone_lacks_it() {
        use oss_proto::ext::banners::{Options, Shown};
        let own = seq(6, 12);
        let frames = |n: usize| Shown::Frames {
            hold: 12,
            frames: own.frames[..n].to_vec(),
        };
        let on = Options {
            max_frames: 4,
            animated: true,
            chat: true,
            over_ship: true,
        };
        let off = Options {
            animated: false,
            ..on
        };
        assert!(should_offer(&own, None, None));
        assert!(should_offer(&own, Some(&Shown::None), Some(on)));
        assert!(!should_offer(&own, None, Some(off)));
        assert!(!should_offer(&own, Some(&frames(6)), Some(on)));
        assert!(!should_offer(&own, Some(&frames(4)), Some(on)));
        let older = Shown::Frames {
            hold: 30,
            frames: own.frames.clone(),
        };
        assert!(should_offer(&own, Some(&older), Some(on)));
        let pack = Shown::Pack {
            pack_idx: 1,
            banner_id: 7,
        };
        assert!(!should_offer(&own, Some(&pack), Some(on)));

        assert_eq!(cut_to(&own, Some(&frames(4))), Some(4));
        assert_eq!(cut_to(&own, Some(&frames(6))), None);
        assert_eq!(cut_to(&own, Some(&older)), None);
        assert_eq!(cut_to(&own, None), None);
    }

    /// A pack banner shows from the pack while cosmetics are on, and as the
    /// classic banner while they are hidden or the pack is missing; a
    /// player's own frames show either way.
    #[test]
    fn pack_banners_follow_show_cosmetics() {
        use oss_proto::ext::banners::Shown;
        let art = seq(3, 20);
        let pack =
            |idx: u16, id: u16| (idx == 2 && id == 40).then_some((20, art.frames.as_slice()));
        let worn = Shown::Pack {
            pack_idx: 2,
            banner_id: 40,
        };
        assert_eq!(resolve(Some(&worn), false, pack), Some(art.clone()));
        assert_eq!(resolve(Some(&worn), true, pack), None);
        let missing = Shown::Pack {
            pack_idx: 3,
            banner_id: 40,
        };
        assert_eq!(resolve(Some(&missing), false, pack), None);
        let own = Shown::Frames {
            hold: 12,
            frames: art.frames.clone(),
        };
        assert_eq!(
            resolve(Some(&own), true, pack),
            Sequence::new(12, art.frames.clone())
        );
        assert_eq!(resolve(Some(&Shown::None), false, pack), None);
        assert_eq!(resolve(None, false, pack), None);
    }

    /// The zone holds your sequence when its copy is the same, or the same
    /// cut to fewer frames; not with another hold, other frames, or none.
    #[test]
    fn a_cut_copy_is_still_yours() {
        let own = seq(6, 12);
        assert!(holds(&own, 12, &own.frames));
        assert!(holds(&own, 12, &own.frames[..4]));
        assert!(!holds(&own, 20, &own.frames));
        assert!(!holds(&own, 12, &own.frames[1..]));
        assert!(!holds(&own, 12, &[]));
        let mut other = own.frames.clone();
        other[2] = frame(99);
        assert!(!holds(&own, 12, &other));
    }

    fn seq(n: u8, hold: u8) -> Sequence {
        Sequence::new(hold, (1..=n).map(frame).collect()).unwrap()
    }

    #[test]
    fn frame_at_follows_the_spec() {
        // hold 12 = 120 ms a frame, 8 frames.
        assert_eq!(frame_at(12, 8, 0), 0);
        assert_eq!(frame_at(12, 8, 119), 0);
        assert_eq!(frame_at(12, 8, 120), 1);
        assert_eq!(frame_at(12, 8, 959), 7);
        assert_eq!(frame_at(12, 8, 960), 0, "wraps");
        assert_eq!(
            frame_at(255, 16, u64::MAX),
            ((u64::MAX / 2550) % 16) as usize
        );
        assert_eq!(frame_at(12, 0, 500), 0);
        assert_eq!(frame_at(0, 4, 500), 0);
    }

    #[test]
    fn a_sequence_needs_a_hold_and_frames_in_range() {
        assert!(Sequence::new(9, vec![frame(1)]).is_none());
        assert!(Sequence::new(10, vec![frame(1)]).is_some());
        assert!(Sequence::new(10, vec![]).is_none());
        assert!(Sequence::new(10, vec![frame(1); 17]).is_none());
        assert!(Sequence::new(255, vec![frame(1); 16]).is_some());
    }

    #[test]
    fn only_the_list_shows_until_the_zone_says() {
        let mut b = Banners::default();
        assert!(b.shows(Place::List));
        assert!(!b.shows(Place::Chat));
        assert!(!b.shows(Place::OverShip));
        b.set_zone(ZoneOptions {
            animated: true,
            chat: true,
            over_ship: false,
            max_frames: 8,
        });
        assert!(b.shows(Place::Chat));
        assert!(!b.shows(Place::OverShip), "the zone has it off");
        b.player.chat = false;
        assert!(!b.shows(Place::Chat), "the player has it off");
        b.clear();
        assert!(!b.shows(Place::Chat), "a new arena waits for form 3 again");
    }

    #[test]
    fn animated_banners_move_and_others_show_frame_zero() {
        let mut b = Banners::default();
        b.player.animate = true;
        b.set(1, Some(seq(4, 10)));
        let classic = frame(99);
        b.plan(&[(Place::List, 1, 0.0)]);
        assert_eq!(b.frame(Place::List, 1, None, 250), Some(&frame(3)));
        // Not planned for chat: frame 0.
        assert_eq!(b.frame(Place::Chat, 1, None, 250), Some(&frame(1)));
        // No sequence: the classic banner.
        assert_eq!(b.frame(Place::List, 2, Some(&classic), 250), Some(&classic));
        assert_eq!(b.frame(Place::List, 2, None, 250), None);
    }

    #[test]
    fn animate_banners_off_shows_frame_zero() {
        let mut b = Banners::default();
        b.player.animate = false;
        b.set(1, Some(seq(4, 10)));
        b.plan(&[(Place::List, 1, 0.0)]);
        assert_eq!(b.frame(Place::List, 1, None, 250), Some(&frame(1)));
    }

    #[test]
    fn the_budget_takes_near_tags_then_the_list_then_chat() {
        let mut b = Banners::default();
        b.player.animate = true;
        for pid in 0..100 {
            b.set(pid, Some(seq(2, 10)));
        }
        b.set(200, Some(seq(1, 10))); // a still banner costs no budget
        let mut wanted = vec![(Place::List, 200, 0.0)];
        for pid in 0..40 {
            wanted.push((Place::Chat, pid, 0.0));
            wanted.push((Place::List, pid, 0.0));
            wanted.push((Place::OverShip, pid, 1000.0 - pid as f32));
        }
        b.plan(&wanted);
        assert_eq!(b.animated.len(), ANIMATED_BUDGET);
        assert!((0..40).all(|p| b.animated.contains(&(Place::OverShip, p))));
        assert_eq!(
            b.animated.iter().filter(|a| a.0 == Place::List).count(),
            24,
            "the list gets what the tags leave"
        );
        assert!(!b.animated.iter().any(|a| a.0 == Place::Chat));
        assert!(!b.animated.contains(&(Place::List, 200)));

        // With 70 tags, the farthest 6 are frame 0.
        let tags: Vec<_> = (0..70).map(|p| (Place::OverShip, p, p as f32)).collect();
        b.plan(&tags);
        assert!(b.animated.contains(&(Place::OverShip, 63)));
        assert!(!b.animated.contains(&(Place::OverShip, 64)));
    }

    #[test]
    fn a_frame_plans_the_next_from_what_it_drew() {
        let mut b = Banners::default();
        b.player.animate = true;
        b.set(1, Some(seq(2, 10)));
        assert_eq!(b.frame(Place::Chat, 1, None, 100), Some(&frame(1)));
        b.want(Place::Chat, 1, 0.0);
        b.end_frame();
        assert_eq!(b.frame(Place::Chat, 1, None, 100), Some(&frame(2)));
        b.end_frame();
        assert_eq!(
            b.frame(Place::Chat, 1, None, 100),
            Some(&frame(1)),
            "not drawn last frame: still"
        );
    }

    #[test]
    fn form_zero_and_leaving_forget_a_sequence() {
        let mut b = Banners::default();
        b.set(1, Some(seq(2, 10)));
        b.set(2, Some(seq(2, 10)));
        b.set(1, None);
        b.remove(2);
        assert!(b.get(1).is_none() && b.get(2).is_none());
    }
}
