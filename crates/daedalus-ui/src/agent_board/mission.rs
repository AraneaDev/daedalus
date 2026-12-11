//! The mission-control frame: where the header, Needs you, Team, Work and Conversation
//! regions and the drawer sit for a board of a given size. Pure geometry; the layout fills
//! each region with its rows.

use crate::geometry::Rect;
use daedalus_proto::board_copy;

/// Outer margin of the board on desktop widths, in logical pixels.
pub(crate) const MARGIN: f32 = 24.;
/// Space between two regions, in logical pixels.
pub(crate) const GUTTER: f32 = 16.;
/// The board is Wide from this width, so a 1440 px window beside the 300 px workspace
/// sidebar shows every region at once.
pub(crate) const WIDE_FROM: f32 = 1100.;
/// Below this width a Wide board narrows Team and Conversation, so Work keeps its room.
pub(crate) const ROOMY_FROM: f32 = 1300.;
/// The board is Medium from this width; below it, Compact.
pub(crate) const MEDIUM_FROM: f32 = 860.;
/// The conversation widens on boards this wide.
pub(crate) const LARGE_FROM: f32 = 2000.;
pub(crate) const TEAM_WIDE: f32 = 300.;
pub(crate) const TEAM_MEDIUM: f32 = 260.;
pub(crate) const CONVERSATION_WIDE: f32 = 380.;
pub(crate) const CONVERSATION_NARROW: f32 = 340.;
pub(crate) const CONVERSATION_LARGE: f32 = 440.;
/// Share of the board the drawer covers on Wide and Medium boards.
pub(crate) const DRAWER_SHARE: f32 = 0.58;
/// One header or heading row.
pub(crate) const ROW: f32 = crate::geometry::BUTTON_HEIGHT + 3.;
/// The band shows this many items before the rest scroll inside it.
pub(crate) const NEEDS_YOU_VISIBLE: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Region {
    Header,
    NeedsYou,
    Team,
    Work,
    Conversation,
    Drawer,
}

impl Region {
    /// The region's name, for its heading and for assistive tech. The header and the
    /// drawer are named by what they show.
    pub fn label(self) -> &'static str {
        match self {
            Self::Header => "Agent Board",
            Self::NeedsYou => board_copy::REGION_NEEDS_YOU,
            Self::Team => board_copy::REGION_TEAM,
            Self::Work => board_copy::REGION_WORK,
            Self::Conversation => board_copy::REGION_CONVERSATION,
            Self::Drawer => board_copy::REGION_DRAWER,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameMode {
    Wide,
    Medium,
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Regions {
    pub header: Rect,
    pub needs_you: Rect,
    pub team: Rect,
    pub work: Rect,
    /// `None` from [`regions`] when the conversation is stacked under the work in one
    /// scroll; the layout then sets it to the part of that scroll the conversation holds.
    pub conversation: Option<Rect>,
    pub drawer: Option<Rect>,
    pub mode: FrameMode,
}

impl Regions {
    pub fn rect(&self, region: Region) -> Option<Rect> {
        match region {
            Region::Header => Some(self.header),
            Region::NeedsYou => Some(self.needs_you),
            Region::Team => Some(self.team),
            Region::Work => Some(self.work),
            Region::Conversation => self.conversation,
            Region::Drawer => self.drawer,
        }
    }

    /// The board's outer margin for this mode.
    pub fn margin(mode: FrameMode, width: f32, scale: f32) -> f32 {
        match mode {
            FrameMode::Wide | FrameMode::Medium => MARGIN * scale,
            // Phone widths keep every pixel they can.
            FrameMode::Compact if width >= 480. * scale => 16. * scale,
            FrameMode::Compact => 8. * scale,
        }
    }

    /// Header rows: the title row and the goal row on a desktop board. A compact board has
    /// `compact_rows`: those two, then rows for the workspace picker and the actions, as many
    /// as keep their labels whole. A compact drawer covers the board up to the title row.
    pub fn header_rows(mode: FrameMode, drawer_open: bool, compact_rows: usize) -> usize {
        match mode {
            FrameMode::Wide | FrameMode::Medium => 2,
            FrameMode::Compact if drawer_open => 1,
            FrameMode::Compact => compact_rows,
        }
    }

    /// One header row: a button's height, less on a short board so six rows always fit.
    pub fn row_height(bounds: Rect, scale: f32) -> f32 {
        let margin = Self::margin(frame_mode(bounds.width, scale), bounds.width, scale);
        (ROW * scale)
            .min((bounds.height - 2. * margin) / 6.)
            .max(1.)
    }
}

pub fn frame_mode(width: f32, scale: f32) -> FrameMode {
    if width >= WIDE_FROM * scale {
        FrameMode::Wide
    } else if width >= MEDIUM_FROM * scale {
        FrameMode::Medium
    } else {
        FrameMode::Compact
    }
}

/// Lays the frame out in `bounds`. `needs_you_rows` sizes the Needs you band (nothing
/// waiting gives it no height); an open drawer covers the work and the conversation, or the
/// whole board below the header on a compact board.
/// `needs_you_height` is the height of the Needs you rows the band shows without
/// scrolling, under its heading; 0 when nothing waits.
pub fn regions(
    bounds: Rect,
    scale: f32,
    needs_you_height: f32,
    drawer_open: bool,
    compact_rows: usize,
) -> Regions {
    let mode = frame_mode(bounds.width, scale);
    let margin = Regions::margin(mode, bounds.width, scale);
    let gutter = GUTTER * scale;
    let x = bounds.x + margin;
    let width = (bounds.width - 2. * margin).max(0.);
    let row = Regions::row_height(bounds, scale);
    let header_height = (Regions::header_rows(mode, drawer_open, compact_rows) as f32 * row)
        .min((bounds.height - 2. * margin).max(0.));
    let header = Rect::new(x, bounds.y + margin, width, header_height);
    let top = header.bottom() + gutter;
    let bottom = (bounds.bottom() - margin).max(top);
    let body = Rect::new(x, top, width, bottom - top);
    let band = |width: f32| {
        if needs_you_height <= 0. {
            return 0.;
        }
        // Never more than half the body, so the work under it stays usable.
        (row + needs_you_height)
            .min(body.height / 2.)
            .min(if width > 0. { f32::INFINITY } else { 0. })
    };
    let side_by_side = |team_width: f32, conversation_width: f32| {
        let team = Rect::new(x, top, team_width.min(width), body.height);
        let work_x = team.right() + gutter;
        let conversation_x = (body.right() - conversation_width).max(work_x);
        let work_right = if conversation_width > 0. {
            conversation_x - gutter
        } else {
            body.right()
        };
        let work_width = (work_right - work_x).max(0.);
        let needs_height = band(work_width);
        let needs_you = Rect::new(work_x, top, work_width, needs_height);
        let work_top = if needs_height > 0. {
            needs_you.bottom() + gutter
        } else {
            top
        };
        let work = Rect::new(work_x, work_top, work_width, (bottom - work_top).max(0.));
        let conversation = (conversation_width > 0.).then(|| {
            Rect::new(
                conversation_x,
                top,
                body.right() - conversation_x,
                body.height,
            )
        });
        (needs_you, team, work, conversation)
    };
    let (needs_you, team, work, conversation) = match mode {
        FrameMode::Wide => {
            let (team, conversation) = if bounds.width >= LARGE_FROM * scale {
                (TEAM_WIDE, CONVERSATION_LARGE)
            } else if bounds.width >= ROOMY_FROM * scale {
                (TEAM_WIDE, CONVERSATION_WIDE)
            } else {
                (TEAM_MEDIUM, CONVERSATION_NARROW)
            };
            side_by_side(team * scale, conversation * scale)
        }
        FrameMode::Medium => side_by_side(TEAM_MEDIUM * scale, 0.),
        FrameMode::Compact => {
            // One column that scrolls as one: the layout places Needs you, Team, Work and
            // Conversation in it and sizes each region to the part of it on screen.
            let empty = Rect::new(x, top, width, 0.);
            (empty, empty, body, Some(Rect::new(x, bottom, width, 0.)))
        }
    };
    let drawer = drawer_open.then(|| match mode {
        FrameMode::Wide | FrameMode::Medium => {
            let drawer_width = (width * DRAWER_SHARE).round();
            Rect::new(body.right() - drawer_width, top, drawer_width, body.height)
        }
        FrameMode::Compact => body,
    });
    Regions {
        header,
        needs_you,
        team,
        work,
        conversation,
        drawer,
        mode,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_regions_sit_side_by_side_inside_the_margin() {
        let frame = regions(Rect::new(0., 0., 1440., 900.), 1., 120., false, 3);
        assert_eq!(frame.mode, FrameMode::Wide);
        assert_eq!(frame.team.x, MARGIN);
        assert_eq!(frame.team.width, TEAM_WIDE);
        let conversation = frame.conversation.unwrap();
        assert_eq!(conversation.width, CONVERSATION_WIDE);
        assert_eq!(conversation.right(), 1440. - MARGIN);
        assert_eq!(frame.work.x, frame.team.right() + GUTTER);
        assert_eq!(frame.work.right() + GUTTER, conversation.x);
        assert_eq!(frame.needs_you.x, frame.work.x);
        assert!(frame.needs_you.bottom() < frame.work.y);
        assert!(frame.drawer.is_none());
    }

    #[test]
    fn a_wide_board_beside_the_sidebar_narrows_team_and_conversation_for_the_work() {
        // A 1440 px window less the 300 px workspace sidebar.
        let frame = regions(Rect::new(0., 0., 1140., 900.), 1., 120., false, 3);
        assert_eq!(frame.mode, FrameMode::Wide);
        assert_eq!(frame.team.width, TEAM_MEDIUM);
        assert_eq!(frame.conversation.unwrap().width, CONVERSATION_NARROW);
        assert_eq!(
            frame.work.width,
            1140. - 2. * MARGIN - 2. * GUTTER - 260. - 340.
        );
    }

    #[test]
    fn nothing_waiting_gives_needs_you_no_height() {
        let frame = regions(Rect::new(0., 0., 1440., 900.), 1., 0., false, 3);
        assert_eq!(frame.needs_you.height, 0.);
        assert_eq!(frame.work.y, frame.team.y);
    }

    #[test]
    fn the_drawer_covers_work_and_conversation() {
        let frame = regions(Rect::new(0., 0., 1440., 900.), 1., 60., true, 3);
        let drawer = frame.drawer.unwrap();
        assert_eq!(drawer.right(), frame.conversation.unwrap().right());
        assert!(drawer.x < frame.work.right());
        assert!(drawer.x > frame.team.right());
        let compact = regions(Rect::new(0., 0., 390., 780.), 1., 60., true, 3);
        assert_eq!(compact.drawer.unwrap().x, compact.team.x);
        assert_eq!(compact.drawer.unwrap().y, compact.needs_you.y);
    }
}
