use super::{Control, SettingsAction, SettingsDialog};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticSection {
    Workspace,
    DaemonSession,
    RecentActivity,
    CachedActivity,
}

impl DiagnosticSection {
    pub fn title(self) -> &'static str {
        match self {
            Self::Workspace => "Workspace",
            Self::DaemonSession => "Daemon session",
            Self::RecentActivity => "Recent workspace activity",
            Self::CachedActivity => "Cached workspace activity",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Diagnostics {
    pub lines: Vec<String>,
    sections: Vec<(usize, DiagnosticSection)>,
}

impl SettingsDialog {
    pub fn set_diagnostics(
        &mut self,
        sections: impl IntoIterator<Item = (DiagnosticSection, Vec<String>)>,
    ) {
        let panel = &mut self.diagnostics;
        panel.lines.clear();
        panel.sections.clear();
        for (section, lines) in sections {
            if !lines.is_empty() {
                panel.sections.push((panel.lines.len(), section));
                panel.lines.extend(lines);
            }
        }
    }

    pub fn diagnostic_report_text(&self) -> String {
        let panel = &self.diagnostics;
        panel
            .sections
            .iter()
            .enumerate()
            .map(|(index, &(start, section))| {
                let end = panel
                    .sections
                    .get(index + 1)
                    .map_or(panel.lines.len(), |&(next, _)| next);
                format!(
                    "{}\n{}",
                    section.title(),
                    panel.lines[start..end].join("\n")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub(crate) fn diagnostic_section(&self, control: Control) -> Option<DiagnosticSection> {
        let Control::DiagnosticHeading(index) = control else {
            return None;
        };
        self.diagnostics
            .sections
            .get(index)
            .map(|&(_, section)| section)
    }

    pub(super) fn diagnostic_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        use Control::*;
        let panel = &self.diagnostics;
        let mut rows = vec![pages, vec![DiagnosticRefresh, DiagnosticCopy]];
        let mut sections = panel.sections.iter().copied().enumerate().peekable();
        for index in 0..panel.lines.len() {
            if let Some((section, (start, _))) = sections.peek().copied()
                && start == index
            {
                rows.push(vec![DiagnosticHeading(section)]);
                sections.next();
            }
            rows.push(vec![DiagnosticLine(index)]);
        }
        rows.push(vec![Cancel]);
        rows
    }

    pub(super) fn diagnostic_label(&self, control: Control) -> Option<String> {
        use Control::*;
        Some(match control {
            DiagnosticsPage => "Diagnostics".into(),
            DiagnosticHeading(_) => self.diagnostic_section(control)?.title().into(),
            DiagnosticLine(index) => self
                .diagnostics
                .lines
                .get(index)
                .cloned()
                .unwrap_or_default(),
            DiagnosticRefresh => "Refresh diagnostics".into(),
            DiagnosticCopy => "Copy diagnostics".into(),
            _ => return self.status_label(control),
        })
    }

    pub(super) fn diagnostic_enabled(&self, control: Control) -> bool {
        use Control::*;
        match control {
            DiagnosticHeading(_) | DiagnosticLine(_) => false,
            DiagnosticCopy => !self.diagnostics.lines.is_empty(),
            _ => self.status_enabled(control),
        }
    }

    pub(super) fn diagnostic_command(&mut self, control: Control) -> SettingsAction {
        match control {
            Control::DiagnosticRefresh => SettingsAction::RefreshDiagnostics,
            Control::DiagnosticCopy => SettingsAction::CopyDiagnostics,
            _ => self.status_command(control),
        }
    }
}
