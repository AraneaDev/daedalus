use super::{HitTarget, Rect, TAB_CLOSE_LOGICAL_WIDTH, TAB_LABEL_PADDING, WorkspaceLayout};
use daedalus_proto::{PaneId, PaneRole};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKind {
    Session(PaneId),
    ScrollLeft,
    ScrollRight,
}

impl TabKind {
    pub fn session(self) -> Option<PaneId> {
        match self {
            Self::Session(id) => Some(id),
            Self::ScrollLeft | Self::ScrollRight => None,
        }
    }

    pub fn hit_target(self) -> HitTarget {
        match self {
            Self::Session(id) => HitTarget::SelectSession(id),
            Self::ScrollLeft => HitTarget::ScrollTerminalTabsLeft,
            Self::ScrollRight => HitTarget::ScrollTerminalTabsRight,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamedTab {
    pub kind: TabKind,
    pub label: String,
    pub rect: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerminalTabScroll {
    pub viewport: Rect,
    /// Offsets and step in logical pixels.
    pub offset: f32,
    pub max_offset: f32,
    pub step: f32,
    pub scrollbar: (Rect, Rect),
    selected_view: (usize, usize),
}

impl WorkspaceLayout {
    pub fn set_named_tabs(
        &mut self,
        entries: &[(PaneId, String)],
        focused: Option<PaneId>,
        offset: Option<f32>,
        scale: f32,
    ) {
        let Some(pane) = self.panes.first() else {
            return;
        };
        self.place_named_tabs(
            pane.tab_strip(scale),
            entries,
            focused,
            offset,
            false,
            scale,
        );
    }

    pub fn set_split_named_tabs(
        &mut self,
        role: PaneRole,
        entries: &[(PaneId, String)],
        focused: Option<PaneId>,
        badge: Option<Rect>,
        offset: Option<f32>,
        scale: f32,
    ) {
        let Some(index) = self.panes.iter().position(|pane| pane.role == role) else {
            return;
        };
        let mut strip = self.panes[index].tab_strip(scale);
        if let Some(badge) = badge {
            strip.width = strip.width.min((badge.x - strip.x - 4. * scale).max(0.));
        }
        self.place_named_tabs(strip, entries, focused, offset, true, scale);
        self.panes[index].has_split_tabs = !self.named_tabs.is_empty();
    }

    fn place_named_tabs(
        &mut self,
        strip: Rect,
        entries: &[(PaneId, String)],
        focused: Option<PaneId>,
        offset: Option<f32>,
        split: bool,
        scale: f32,
    ) {
        let left = strip.x + 3. * scale;
        let right = self
            .preview_tab
            .map_or(strip.right(), |tab| tab.rect.x - 3. * scale);
        let available = (right - left).max(0.);
        if entries.is_empty() || available < 1. {
            return;
        }
        let region = Rect::new(left, strip.y, available, strip.height);
        let minimum = if split { 76. } else { 100. };
        let preferred = if split { 96. } else { 148. };
        let capacity = ((available / (minimum * scale)).floor() as usize).max(3);
        if entries.len() > capacity || (entries.len() >= 3 && available < 150. * scale) {
            self.place_scrolling_tabs(region, entries, focused, offset, preferred * scale, scale);
        } else {
            let width = (available / entries.len() as f32).min(preferred * scale);
            let mut spare = (available - width * entries.len() as f32).max(0.);
            let close = if split { 0. } else { TAB_CLOSE_LOGICAL_WIDTH };
            let selected_extra = entries
                .iter()
                .find(|(id, _)| Some(*id) == focused)
                .map_or(0., |(_, label)| {
                    preferred_tab_extra(label, close, width, scale).min(spare)
                });
            spare -= selected_extra;
            let mut x = left;
            for (id, label) in entries {
                let extra = if Some(*id) == focused {
                    selected_extra
                } else {
                    let extra = preferred_tab_extra(label, 0., width, scale).min(spare);
                    spare -= extra;
                    extra
                };
                self.named_tabs.push(NamedTab {
                    kind: TabKind::Session(*id),
                    label: label.clone(),
                    rect: Rect::new(x, strip.y, width + extra, strip.height),
                });
                x += width + extra;
            }
            if let Some(tab) = &mut self.preview_tab {
                let left = (x + 3. * scale).min(tab.rect.x);
                tab.close.x -= tab.rect.x - left;
                tab.rect.x = left;
            }
        }
        if !split
            && let Some(id) = focused
            && let Some(tab) = self
                .named_tabs
                .iter()
                .find(|tab| tab.kind.session() == Some(id))
            && tab.rect.width >= 52. * scale
        {
            let width = (TAB_CLOSE_LOGICAL_WIDTH * scale).min(tab.rect.width - 30. * scale);
            let rect = Rect::new(tab.rect.right() - width, tab.rect.y, width, tab.rect.height);
            if self.terminal_tab_scroll.is_none_or(|scroll| {
                rect.x >= scroll.viewport.x && rect.right() <= scroll.viewport.right()
            }) {
                self.close_tab = Some((id, rect));
            }
        }
    }

    fn place_scrolling_tabs(
        &mut self,
        strip: Rect,
        entries: &[(PaneId, String)],
        focused: Option<PaneId>,
        offset: Option<f32>,
        preferred: f32,
        scale: f32,
    ) {
        let arrow_width = (strip.width / 4.).min(26. * scale);
        let viewport = Rect::new(
            strip.x + arrow_width,
            strip.y,
            strip.width - 2. * arrow_width,
            strip.height,
        );
        let width = preferred.min(viewport.width);
        let total_width = entries.len() as f32 * width;
        let limit = (total_width - viewport.width).max(0.);
        let selected = entries
            .iter()
            .position(|(id, _)| Some(*id) == focused)
            .unwrap_or(0);
        let reveal = ((selected + 1) as f32 * width - viewport.width).clamp(0., limit);
        let offset = offset
            .map_or(reveal, |logical| logical * scale)
            .clamp(0., limit);
        let track = Rect::new(
            viewport.x,
            viewport.bottom() - 3. * scale,
            viewport.width,
            3. * scale,
        );
        let thumb_width = (viewport.width / total_width * track.width)
            .clamp((16. * scale).min(track.width), track.width);
        let thumb = Rect::new(
            track.x + offset / limit.max(1.) * (track.width - thumb_width),
            track.y,
            thumb_width,
            track.height,
        );
        self.terminal_tab_scroll = Some(TerminalTabScroll {
            viewport,
            offset: offset / scale,
            max_offset: limit / scale,
            step: width / scale,
            scrollbar: (track, thumb),
            selected_view: (
                ((reveal - 0.01) / width).ceil().max(0.) as usize,
                ((reveal + viewport.width + 0.01) / width).floor() as usize,
            ),
        });
        self.named_tabs.push(NamedTab {
            kind: TabKind::ScrollLeft,
            label: "‹".into(),
            rect: Rect::new(strip.x, strip.y, arrow_width, strip.height),
        });
        for (index, (id, label)) in entries.iter().enumerate() {
            let rect = Rect::new(
                viewport.x + index as f32 * width - offset,
                viewport.y,
                width,
                viewport.height,
            );
            if rect.intersection(viewport).is_some() {
                self.named_tabs.push(NamedTab {
                    kind: TabKind::Session(*id),
                    label: label.clone(),
                    rect,
                });
            }
        }
        self.named_tabs.push(NamedTab {
            kind: TabKind::ScrollRight,
            label: "›".into(),
            rect: Rect::new(viewport.right(), strip.y, arrow_width, strip.height),
        });
    }

    pub fn visible_terminal_tab(&self, tab: &NamedTab) -> Option<Rect> {
        match (tab.kind, self.terminal_tab_scroll) {
            (TabKind::Session(_), Some(scroll)) => tab.rect.intersection(scroll.viewport),
            _ => Some(tab.rect),
        }
    }

    pub fn terminal_tab_is_fully_visible(&self, tab: &NamedTab) -> bool {
        self.terminal_tab_scroll.is_none_or(|scroll| {
            tab.rect.x >= scroll.viewport.x && tab.rect.right() <= scroll.viewport.right() + 0.01
        })
    }

    pub fn terminal_tab_visible_on_selection(&self, index: usize) -> bool {
        self.terminal_tab_scroll
            .map_or(index < self.named_tabs.len(), |scroll| {
                (scroll.selected_view.0..scroll.selected_view.1).contains(&index)
            })
    }

    pub fn terminal_tab_target(&self, x: f32, y: f32) -> Option<HitTarget> {
        if let Some((id, rect)) = self.close_tab
            && rect.contains(x, y)
        {
            return Some(HitTarget::CloseSession(id));
        }
        self.named_tabs
            .iter()
            .find(|tab| {
                self.visible_terminal_tab(tab)
                    .is_some_and(|rect| rect.contains(x, y))
            })
            .map(|tab| tab.kind.hit_target())
    }
}

fn preferred_tab_extra(label: &str, close_width: f32, width: f32, scale: f32) -> f32 {
    let text_width = label.width() as f32 * 9.;
    let preferred = (text_width + 2. * TAB_LABEL_PADDING + 36. + close_width).min(240.);
    (preferred * scale - width).max(0.)
}
