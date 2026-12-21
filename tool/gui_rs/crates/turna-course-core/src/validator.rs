//! Shared validation result types and the `CourseValidator` trait used by the
//! native validation engine. Production builds never invoke Python; differential
//! tests against `tool/course_cli.py` live in the test-only `cli_validator` module.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProblemLevel {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub level: ProblemLevel,
    pub message: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationResult {
    pub ok: bool,
    pub error_count: usize,
    pub problems: Vec<Problem>,
}

impl ValidationResult {
    pub fn ok_empty() -> Self {
        Self {
            ok: true,
            error_count: 0,
            problems: Vec::new(),
        }
    }
}

use crate::model::CourseBundle;

pub trait CourseValidator: Send + Sync {
    fn validate(&self, course_dir: &Path) -> ValidationResult;
    fn lint(&self, course_dir: &Path) -> Vec<Problem>;
    /// Optional direct in-memory bundle validation without reading stale disk state.
    fn validate_bundle_in_memory(&self, _bundle: &CourseBundle) -> Option<ValidationResult> {
        None
    }
    /// Optional direct in-memory bundle linting with optional disk dir for media checks.
    fn lint_bundle_in_memory(
        &self,
        _bundle: &CourseBundle,
        _course_dir: Option<&Path>,
    ) -> Option<Vec<Problem>> {
        None
    }
}

/// No-op validator useful for offline unit tests.
pub struct NoopValidator;

impl CourseValidator for NoopValidator {
    fn validate(&self, _course_dir: &Path) -> ValidationResult {
        ValidationResult::ok_empty()
    }

    fn lint(&self, _course_dir: &Path) -> Vec<Problem> {
        Vec::new()
    }
}
