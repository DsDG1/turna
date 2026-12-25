pub mod blueprint;
pub mod copilot;
pub mod editor;
pub mod git_library;
pub mod health;
pub mod overview;
pub mod resources;
pub mod teacher;
pub mod tree;
pub mod workshop;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectedNode {
    None,
    Section(String),
    Unit {
        section_id: String,
        unit_id: String,
    },
    Lesson {
        section_id: String,
        unit_id: String,
        lesson_id: String,
    },
}
