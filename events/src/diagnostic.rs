use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
}

impl Diagnostic {
    pub fn render(&self) -> String {
        let severity = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        match (&self.file, self.line) {
            (Some(file), Some(line)) => {
                format!(
                    "{}:{}: {}[{}]: {}",
                    file.display(),
                    line,
                    severity,
                    self.code,
                    self.message
                )
            }
            (Some(file), None) => {
                format!(
                    "{}: {}[{}]: {}",
                    file.display(),
                    severity,
                    self.code,
                    self.message
                )
            }
            (None, Some(line)) => format!(
                "line {}: {}[{}]: {}",
                line, severity, self.code, self.message
            ),
            (None, None) => format!("{}[{}]: {}", severity, self.code, self.message),
        }
    }
}

#[derive(Debug, Default)]
pub struct Diagnostics {
    items: Vec<Diagnostic>,
}

impl Diagnostics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, diagnostic: Diagnostic) {
        self.items.push(diagnostic);
    }

    pub fn error(
        &mut self,
        code: &'static str,
        file: impl AsRef<Path>,
        line: Option<usize>,
        message: impl Into<String>,
    ) {
        self.push(Diagnostic {
            severity: Severity::Error,
            code,
            message: message.into(),
            file: Some(file.as_ref().to_path_buf()),
            line,
        });
    }

    pub fn warning(
        &mut self,
        code: &'static str,
        file: impl AsRef<Path>,
        line: Option<usize>,
        message: impl Into<String>,
    ) {
        self.push(Diagnostic {
            severity: Severity::Warning,
            code,
            message: message.into(),
            file: Some(file.as_ref().to_path_buf()),
            line,
        });
    }

    pub fn error_plain(&mut self, code: &'static str, message: impl Into<String>) {
        self.push(Diagnostic {
            severity: Severity::Error,
            code,
            message: message.into(),
            file: None,
            line: None,
        });
    }

    pub fn warning_plain(&mut self, code: &'static str, message: impl Into<String>) {
        self.push(Diagnostic {
            severity: Severity::Warning,
            code,
            message: message.into(),
            file: None,
            line: None,
        });
    }

    pub fn extend(&mut self, other: Diagnostics) {
        self.items.extend(other.items);
    }

    pub fn has_errors(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.severity == Severity::Error)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn error_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.severity == Severity::Error)
            .count()
    }

    pub fn warning_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.severity == Severity::Warning)
            .count()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> {
        self.items.iter()
    }

    pub fn into_items(self) -> Vec<Diagnostic> {
        self.items
    }
}
