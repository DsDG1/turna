//! Embedded Lucide SVG icon kit (zero external runtime files, theme-tinted via white base SVG).
//!
//! Directly reuses the canonical SVG icon library from `tool/gui/src/icons/svg/`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use egui::{Color32, Image, ImageSource, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum Icon {
    AlertCircle,
    AlertTriangle,
    BookOpen,
    Bot,
    Check,
    CheckCircle,
    ChevronsDownUp,
    ChevronsUpDown,
    Clock,
    Code,
    Copy,
    Download,
    ExternalLink,
    Eye,
    FileText,
    Filter,
    Folder,
    FolderOpen,
    GitBranch,
    GraduationCap,
    Image,
    Info,
    Layers,
    Library,
    Link,
    Map,
    Mic,
    Package,
    PanelLeft,
    PanelRight,
    Pause,
    Pencil,
    Play,
    Plus,
    RefreshCw,
    Rocket,
    Save,
    Search,
    Settings,
    Sparkles,
    Tag,
    Trash,
    Upload,
    X,
    Zap,
}

impl Icon {
    fn raw_svg(self) -> (&'static str, &'static str) {
        match self {
            Icon::AlertCircle => ("alert_circle", include_str!("../../../../gui/src/icons/svg/alert-circle.svg")),
            Icon::AlertTriangle => ("alert_triangle", include_str!("../../../../gui/src/icons/svg/alert-triangle.svg")),
            Icon::BookOpen => ("book_open", include_str!("../../../../gui/src/icons/svg/book-open.svg")),
            Icon::Bot => ("bot", include_str!("../../../../gui/src/icons/svg/bot.svg")),
            Icon::Check => ("check", include_str!("../../../../gui/src/icons/svg/check.svg")),
            Icon::CheckCircle => ("check_circle", include_str!("../../../../gui/src/icons/svg/check-circle.svg")),
            Icon::ChevronsDownUp => ("chevrons_down_up", include_str!("../../../../gui/src/icons/svg/chevrons-down-up.svg")),
            Icon::ChevronsUpDown => ("chevrons_up_down", include_str!("../../../../gui/src/icons/svg/chevrons-up-down.svg")),
            Icon::Clock => ("clock", include_str!("../../../../gui/src/icons/svg/clock.svg")),
            Icon::Code => ("code", include_str!("../../../../gui/src/icons/svg/code.svg")),
            Icon::Copy => ("copy", include_str!("../../../../gui/src/icons/svg/copy.svg")),
            Icon::Download => ("download", include_str!("../../../../gui/src/icons/svg/download.svg")),
            Icon::ExternalLink => ("external_link", include_str!("../../../../gui/src/icons/svg/external-link.svg")),
            Icon::Eye => ("eye", include_str!("../../../../gui/src/icons/svg/eye.svg")),
            Icon::FileText => ("file_text", include_str!("../../../../gui/src/icons/svg/file-text.svg")),
            Icon::Filter => ("filter", include_str!("../../../../gui/src/icons/svg/filter.svg")),
            Icon::Folder => ("folder", include_str!("../../../../gui/src/icons/svg/folder.svg")),
            Icon::FolderOpen => ("folder_open", include_str!("../../../../gui/src/icons/svg/folder-open.svg")),
            Icon::GitBranch => ("git_branch", include_str!("../../../../gui/src/icons/svg/git-branch.svg")),
            Icon::GraduationCap => ("graduation_cap", include_str!("../../../../gui/src/icons/svg/graduation-cap.svg")),
            Icon::Image => ("image", include_str!("../../../../gui/src/icons/svg/image.svg")),
            Icon::Info => ("info", include_str!("../../../../gui/src/icons/svg/info.svg")),
            Icon::Layers => ("layers", include_str!("../../../../gui/src/icons/svg/layers.svg")),
            Icon::Library => ("library", include_str!("../../../../gui/src/icons/svg/library.svg")),
            Icon::Link => ("link", include_str!("../../../../gui/src/icons/svg/link.svg")),
            Icon::Map => ("map", include_str!("../../../../gui/src/icons/svg/map.svg")),
            Icon::Mic => ("mic", include_str!("../../../../gui/src/icons/svg/mic.svg")),
            Icon::Package => ("package", include_str!("../../../../gui/src/icons/svg/package.svg")),
            Icon::PanelLeft => ("panel_left", include_str!("../../../../gui/src/icons/svg/panel-left.svg")),
            Icon::PanelRight => ("panel_right", include_str!("../../../../gui/src/icons/svg/panel-right.svg")),
            Icon::Pause => ("pause", include_str!("../../../../gui/src/icons/svg/pause.svg")),
            Icon::Pencil => ("pencil", include_str!("../../../../gui/src/icons/svg/pencil.svg")),
            Icon::Play => ("play", include_str!("../../../../gui/src/icons/svg/play.svg")),
            Icon::Plus => ("plus", include_str!("../../../../gui/src/icons/svg/plus.svg")),
            Icon::RefreshCw => ("refresh_cw", include_str!("../../../../gui/src/icons/svg/refresh-cw.svg")),
            Icon::Rocket => ("rocket", include_str!("../../../../gui/src/icons/svg/rocket.svg")),
            Icon::Save => ("save", include_str!("../../../../gui/src/icons/svg/save.svg")),
            Icon::Search => ("search", include_str!("../../../../gui/src/icons/svg/search.svg")),
            Icon::Settings => ("settings", include_str!("../../../../gui/src/icons/svg/settings.svg")),
            Icon::Sparkles => ("sparkles", include_str!("../../../../gui/src/icons/svg/sparkles.svg")),
            Icon::Tag => ("tag", include_str!("../../../../gui/src/icons/svg/tag.svg")),
            Icon::Trash => ("trash", include_str!("../../../../gui/src/icons/svg/trash-2.svg")),
            Icon::Upload => ("upload", include_str!("../../../../gui/src/icons/svg/upload.svg")),
            Icon::X => ("x", include_str!("../../../../gui/src/icons/svg/x.svg")),
            Icon::Zap => ("zap", include_str!("../../../../gui/src/icons/svg/zap.svg")),
        }
    }

    /// Return a white-stroke SVG byte slice cached for lifetime `'static` so `Image::tint()`
    /// renders cleanly in any theme color.
    fn white_svg_bytes(self) -> (&'static str, &'static [u8]) {
        static CACHE: OnceLock<Mutex<HashMap<Icon, (&'static str, &'static [u8])>>> = OnceLock::new();
        let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let mut guard = map.lock().expect("icon cache lock");
        if let Some(&entry) = guard.get(&self) {
            return entry;
        }
        let (name, raw) = self.raw_svg();
        let uri: &'static str = Box::leak(format!("bytes://turna_icon_{name}.svg").into_boxed_str());
        let white_svg = raw.replace("currentColor", "#FFFFFF");
        let bytes: &'static [u8] = Box::leak(white_svg.into_bytes().into_boxed_slice());
        let entry = (uri, bytes);
        guard.insert(self, entry);
        entry
    }

    pub fn image_source(self) -> ImageSource<'static> {
        let (uri, bytes) = self.white_svg_bytes();
        ImageSource::Bytes {
            uri: uri.into(),
            bytes: bytes.into(),
        }
    }

    pub fn widget(self, size: f32, tint: Color32) -> Image<'static> {
        Image::new(self.image_source())
            .fit_to_exact_size(Vec2::splat(size))
            .tint(tint)
    }
}
