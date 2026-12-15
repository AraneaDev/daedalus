use super::types::Divider;
use super::{AGENT_WIDTH_RATIO, Rect, WorkspaceLayout};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DividerChange {
    Decrease,
    Increase,
    Minimum,
    Maximum,
    Percent(u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DividerGeometry {
    pub divider: Divider,
    pub bounds: Rect,
    pub origin: f32,
    pub extent: f32,
    pub center: f32,
}

impl DividerGeometry {
    pub fn grip(self, scale: f32) -> Rect {
        let bounds = self.bounds;
        let length = 24. * scale;
        let thickness = 2. * scale;
        if self.divider.is_column() {
            let length = length.min(bounds.height);
            Rect::new(
                self.center - thickness / 2.,
                bounds.y + (bounds.height - length) / 2.,
                thickness,
                length,
            )
        } else {
            let length = length.min(bounds.width);
            Rect::new(
                bounds.x + (bounds.width - length) / 2.,
                self.center - thickness / 2.,
                length,
                thickness,
            )
        }
    }
}

impl WorkspaceLayout {
    /// Shared divider hit regions and visible grips, based on the final pane geometry.
    pub fn dividers(&self, scale: f32) -> Vec<DividerGeometry> {
        if self.task_split {
            return self.task_dividers.clone();
        }
        let [agent, service, runner] = self.panes.as_slice() else {
            return Vec::new();
        };
        let (agent, service, runner) = (agent.outer, service.outer, runner.outer);
        let reach = 5. * scale;
        let row = |divider, center: f32, from: Rect, origin, end| DividerGeometry {
            divider,
            bounds: Rect::new(from.x, center - reach, from.width, 2. * reach),
            origin,
            extent: end - origin,
            center,
        };
        if self.stacked {
            vec![
                row(
                    Divider::UpperRow,
                    service.y,
                    service,
                    agent.y,
                    runner.bottom(),
                ),
                row(
                    Divider::LowerRow,
                    runner.y,
                    runner,
                    agent.y,
                    runner.bottom(),
                ),
            ]
        } else {
            let gutter = (service.x - agent.right()) / 2.;
            let origin = agent.x - gutter;
            let center = agent.right() + gutter;
            vec![
                DividerGeometry {
                    divider: Divider::Column,
                    bounds: Rect::new(center - reach, agent.y, 2. * reach, agent.height),
                    origin,
                    extent: service.right() + gutter - origin,
                    center,
                },
                row(
                    Divider::RightRow,
                    service.bottom() + gutter,
                    service,
                    service.y - gutter,
                    runner.bottom() + gutter,
                ),
            ]
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PaneSplits {
    pub(super) column: f32,
    pub(super) right_row: f32,
    pub(super) upper: f32,
    pub(super) lower: f32,
}

impl Default for PaneSplits {
    fn default() -> Self {
        Self {
            column: AGENT_WIDTH_RATIO,
            right_row: 0.5,
            upper: 0.5,
            lower: 0.75,
        }
    }
}

impl PaneSplits {
    pub fn portable(&self, split_view: bool) -> daedalus_proto::workbench::WorkbenchLayout {
        daedalus_proto::workbench::WorkbenchLayout {
            upper_preset: None,
            lower_preset: None,
            split_view,
            splits: [
                ("column", self.column),
                ("right_row", self.right_row),
                ("upper", self.upper),
                ("lower", self.lower),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), (value * 1000.).round() as u16))
            .collect(),
        }
    }

    pub fn from_portable(layout: &daedalus_proto::workbench::WorkbenchLayout) -> Self {
        let mut splits = Self::default();
        let get = |name| {
            layout
                .splits
                .get(name)
                .map(|value| f32::from(*value) / 1000.)
        };
        if let Some(value) = get("column") {
            splits.move_divider(Divider::Column, value);
        }
        if let Some(value) = get("right_row") {
            splits.move_divider(Divider::RightRow, value);
        }
        if let Some(value) = get("lower") {
            splits.lower = value.clamp(0.2, 0.9);
        }
        splits.move_divider(Divider::UpperRow, get("upper").unwrap_or(splits.upper));
        splits
    }
    pub fn fraction(self, divider: Divider) -> f32 {
        match divider {
            Divider::Column => self.column,
            Divider::RightRow => self.right_row,
            Divider::UpperRow => self.upper,
            Divider::LowerRow => self.lower,
            Divider::Task { .. } => unreachable!("task splits belong to their task"),
        }
    }

    pub fn limits(self, divider: Divider) -> (f32, f32) {
        match divider {
            Divider::Task { .. } | Divider::Column | Divider::RightRow => (0.15, 0.85),
            Divider::UpperRow => (0.1, self.lower - 0.1),
            Divider::LowerRow => (self.upper + 0.1, 0.9),
        }
    }

    pub fn adjust_divider(&mut self, divider: Divider, change: DividerChange) {
        let fraction = self.fraction(divider);
        let (min, max) = self.limits(divider);
        let value = match change {
            DividerChange::Decrease => fraction - 0.025,
            DividerChange::Increase => fraction + 0.025,
            DividerChange::Minimum => min,
            DividerChange::Maximum => max,
            DividerChange::Percent(percent) => f32::from(percent) / 100.,
        };
        self.move_divider(divider, value);
    }

    pub fn move_divider(&mut self, divider: Divider, fraction: f32) {
        let (min, max) = self.limits(divider);
        let fraction = fraction.clamp(min, max);
        match divider {
            Divider::Column => self.column = fraction,
            Divider::RightRow => self.right_row = fraction,
            Divider::UpperRow => self.upper = fraction,
            Divider::LowerRow => self.lower = fraction,
            Divider::Task { .. } => unreachable!("task splits belong to their task"),
        }
    }
}
