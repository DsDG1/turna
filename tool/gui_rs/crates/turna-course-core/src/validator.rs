//! Validation & lint bridge to `tool/course_cli.py`.
//!
//! Preserves the "Validation Single Source" invariant in Phase 1 by invoking
//! `course_cli.py validate --format json` and `course_cli.py lint`.

use std::path::{Path, PathBuf};
use std::process::Command;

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

/// Invokes `tool/course_cli.py` via Python subprocess.
#[derive(Debug, Clone)]
pub struct CourseCliValidator {
    pub python_bin: String,
    pub course_cli_path: PathBuf,
}

impl CourseCliValidator {
    pub fn new(python_bin: impl Into<String>, course_cli_path: impl Into<PathBuf>) -> Self {
        Self {
            python_bin: python_bin.into(),
            course_cli_path: course_cli_path.into(),
        }
    }

    /// Auto-discover `tool/course_cli.py` by walking up from `start_dir` (or current dir).
    pub fn discover(start_dir: Option<&Path>) -> Option<Self> {
        let mut cur = match start_dir {
            Some(p) => p.to_path_buf(),
            None => std::env::current_dir().ok()?,
        };
        loop {
            let candidate = cur.join("tool").join("course_cli.py");
            if candidate.is_file() {
                return Some(Self::new("python", candidate));
            }
            if !cur.pop() {
                break;
            }
        }
        None
    }
}

#[derive(Deserialize)]
struct CliValidatePayload {
    #[serde(default)]
    ok: bool,
    #[serde(rename = "errorCount", default)]
    error_count: usize,
    #[serde(default)]
    problems: Vec<CliProblem>,
}

#[derive(Deserialize)]
struct CliProblem {
    #[serde(default)]
    level: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    path: String,
}

pub fn parse_validate_json(stdout: &str, err_hint: &str) -> ValidationResult {
    match serde_json::from_str::<CliValidatePayload>(stdout) {
        Ok(payload) => {
            let problems = payload
                .problems
                .into_iter()
                .map(|p| Problem {
                    level: if p.level.eq_ignore_ascii_case("warning") {
                        ProblemLevel::Warning
                    } else {
                        ProblemLevel::Error
                    },
                    message: p.message,
                    path: p.path,
                })
                .collect();
            ValidationResult {
                ok: payload.ok,
                error_count: payload.error_count,
                problems,
            }
        }
        Err(_) => ValidationResult {
            ok: false,
            error_count: 1,
            problems: vec![Problem {
                level: ProblemLevel::Error,
                message: format!("validate 无效输出: {}", err_hint.trim()),
                path: String::new(),
            }],
        },
    }
}

pub fn parse_lint_lines(stdout: &str) -> Vec<Problem> {
    let mut problems = Vec::new();
    for raw in stdout.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("ERROR:") {
            problems.push(Problem {
                level: ProblemLevel::Error,
                message: rest.trim().to_string(),
                path: String::new(),
            });
        } else if let Some(rest) = line.strip_prefix("WARNING:") {
            problems.push(Problem {
                level: ProblemLevel::Warning,
                message: rest.trim().to_string(),
                path: String::new(),
            });
        }
    }
    problems
}

impl CourseValidator for CourseCliValidator {
    fn validate(&self, course_dir: &Path) -> ValidationResult {
        let abs_dir = course_dir
            .canonicalize()
            .unwrap_or_else(|_| course_dir.to_path_buf());
        let output = Command::new(&self.python_bin)
            .arg(&self.course_cli_path)
            .arg("--course-dir")
            .arg(&abs_dir)
            .arg("validate")
            .arg("--format")
            .arg("json")
            .output();

        match output {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                let hint = if !stderr.trim().is_empty() {
                    stderr.as_ref()
                } else {
                    stdout.as_ref()
                };
                parse_validate_json(&stdout, hint)
            }
            Err(e) => ValidationResult {
                ok: false,
                error_count: 1,
                problems: vec![Problem {
                    level: ProblemLevel::Error,
                    message: format!("无法启动 course_cli validate: {e}"),
                    path: String::new(),
                }],
            },
        }
    }

    fn lint(&self, course_dir: &Path) -> Vec<Problem> {
        let abs_dir = course_dir
            .canonicalize()
            .unwrap_or_else(|_| course_dir.to_path_buf());
        let output = Command::new(&self.python_bin)
            .arg(&self.course_cli_path)
            .arg("--course-dir")
            .arg(&abs_dir)
            .arg("lint")
            .output();

        match output {
            Ok(out) => parse_lint_lines(&String::from_utf8_lossy(&out.stdout)),
            Err(e) => vec![Problem {
                level: ProblemLevel::Warning,
                message: format!("无法启动 course_cli lint: {e}"),
                path: String::new(),
            }],
        }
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
