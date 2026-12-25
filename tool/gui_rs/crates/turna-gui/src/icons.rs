//! Embedded Lucide SVG icon kit (zero external runtime files, theme-tinted via white base SVG).
//!
//! All 53 canonical Lucide SVGs are self-contained inside `crates/turna-gui/assets/icons/`
//! so `tool/gui_rs` builds with zero compile-time dependency on the retired Python editor.

use std::sync::OnceLock;

use egui::{Color32, Image, ImageSource, Vec2};

type CachedIcon = (&'static str, &'static [u8]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
#[allow(dead_code)]
pub enum Icon {
    AlertCircle,
    AlertTriangle,
    Archive,
    BookOpen,
    Bot,
    Check,
    CheckCircle,
    ChevronDown,
    ChevronRight,
    ChevronUp,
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
    Loader,
    Map,
    Maximize2,
    Menu,
    Mic,
    MoreHorizontal,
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
            Icon::AlertCircle => (
                "alert_circle",
                include_str!("../assets/icons/alert-circle.svg"),
            ),
            Icon::AlertTriangle => (
                "alert_triangle",
                include_str!("../assets/icons/alert-triangle.svg"),
            ),
            Icon::Archive => ("archive", include_str!("../assets/icons/archive.svg")),
            Icon::BookOpen => ("book_open", include_str!("../assets/icons/book-open.svg")),
            Icon::Bot => ("bot", include_str!("../assets/icons/bot.svg")),
            Icon::Check => ("check", include_str!("../assets/icons/check.svg")),
            Icon::CheckCircle => (
                "check_circle",
                include_str!("../assets/icons/check-circle.svg"),
            ),
            Icon::ChevronDown => (
                "chevron_down",
                include_str!("../assets/icons/chevron-down.svg"),
            ),
            Icon::ChevronRight => (
                "chevron_right",
                include_str!("../assets/icons/chevron-right.svg"),
            ),
            Icon::ChevronUp => ("chevron_up", include_str!("../assets/icons/chevron-up.svg")),
            Icon::ChevronsDownUp => (
                "chevrons_down_up",
                include_str!("../assets/icons/chevrons-down-up.svg"),
            ),
            Icon::ChevronsUpDown => (
                "chevrons_up_down",
                include_str!("../assets/icons/chevrons-up-down.svg"),
            ),
            Icon::Clock => ("clock", include_str!("../assets/icons/clock.svg")),
            Icon::Code => ("code", include_str!("../assets/icons/code.svg")),
            Icon::Copy => ("copy", include_str!("../assets/icons/copy.svg")),
            Icon::Download => ("download", include_str!("../assets/icons/download.svg")),
            Icon::ExternalLink => (
                "external_link",
                include_str!("../assets/icons/external-link.svg"),
            ),
            Icon::Eye => ("eye", include_str!("../assets/icons/eye.svg")),
            Icon::FileText => ("file_text", include_str!("../assets/icons/file-text.svg")),
            Icon::Filter => ("filter", include_str!("../assets/icons/filter.svg")),
            Icon::Folder => ("folder", include_str!("../assets/icons/folder.svg")),
            Icon::FolderOpen => (
                "folder_open",
                include_str!("../assets/icons/folder-open.svg"),
            ),
            Icon::GitBranch => ("git_branch", include_str!("../assets/icons/git-branch.svg")),
            Icon::GraduationCap => (
                "graduation_cap",
                include_str!("../assets/icons/graduation-cap.svg"),
            ),
            Icon::Image => ("image", include_str!("../assets/icons/image.svg")),
            Icon::Info => ("info", include_str!("../assets/icons/info.svg")),
            Icon::Layers => ("layers", include_str!("../assets/icons/layers.svg")),
            Icon::Library => ("library", include_str!("../assets/icons/library.svg")),
            Icon::Link => ("link", include_str!("../assets/icons/link.svg")),
            Icon::Loader => ("loader", include_str!("../assets/icons/loader.svg")),
            Icon::Map => ("map", include_str!("../assets/icons/map.svg")),
            Icon::Maximize2 => ("maximize_2", include_str!("../assets/icons/maximize-2.svg")),
            Icon::Menu => ("menu", include_str!("../assets/icons/menu.svg")),
            Icon::Mic => ("mic", include_str!("../assets/icons/mic.svg")),
            Icon::MoreHorizontal => (
                "more_horizontal",
                include_str!("../assets/icons/more-horizontal.svg"),
            ),
            Icon::Package => ("package", include_str!("../assets/icons/package.svg")),
            Icon::PanelLeft => ("panel_left", include_str!("../assets/icons/panel-left.svg")),
            Icon::PanelRight => (
                "panel_right",
                include_str!("../assets/icons/panel-right.svg"),
            ),
            Icon::Pause => ("pause", include_str!("../assets/icons/pause.svg")),
            Icon::Pencil => ("pencil", include_str!("../assets/icons/pencil.svg")),
            Icon::Play => ("play", include_str!("../assets/icons/play.svg")),
            Icon::Plus => ("plus", include_str!("../assets/icons/plus.svg")),
            Icon::RefreshCw => ("refresh_cw", include_str!("../assets/icons/refresh-cw.svg")),
            Icon::Rocket => ("rocket", include_str!("../assets/icons/rocket.svg")),
            Icon::Save => ("save", include_str!("../assets/icons/save.svg")),
            Icon::Search => ("search", include_str!("../assets/icons/search.svg")),
            Icon::Settings => ("settings", include_str!("../assets/icons/settings.svg")),
            Icon::Sparkles => ("sparkles", include_str!("../assets/icons/sparkles.svg")),
            Icon::Tag => ("tag", include_str!("../assets/icons/tag.svg")),
            Icon::Trash => ("trash", include_str!("../assets/icons/trash-2.svg")),
            Icon::Upload => ("upload", include_str!("../assets/icons/upload.svg")),
            Icon::X => ("x", include_str!("../assets/icons/x.svg")),
            Icon::Zap => ("zap", include_str!("../assets/icons/zap.svg")),
        }
    }

    /// Return a white-stroke SVG byte slice cached for lifetime `'static` in a lock-free
    /// `OnceLock` array indexed by variant discriminant so `Image::tint()` renders cleanly
    /// in any theme color with zero mutex contention.
    #[inline]
    fn white_svg_bytes(self) -> CachedIcon {
        const ICON_COUNT: usize = Icon::Zap as usize + 1;
        static CACHE: [OnceLock<CachedIcon>; ICON_COUNT] = [const { OnceLock::new() }; ICON_COUNT];

        *CACHE[self as usize].get_or_init(|| {
            let (name, raw) = self.raw_svg();
            let uri: &'static str =
                Box::leak(format!("bytes://turna_icon_{name}.svg").into_boxed_str());
            let white_svg = raw.replace("currentColor", "#FFFFFF");
            let bytes: &'static [u8] = Box::leak(white_svg.into_bytes().into_boxed_slice());
            (uri, bytes)
        })
    }

    pub fn image_source(self) -> ImageSource<'static> {
        let (uri, bytes) = self.white_svg_bytes();
        ImageSource::Bytes {
            uri: uri.into(),
            bytes: bytes.into(),
        }
    }

    /// Snap fractional icon sizes (e.g. `13.5`, `14.5`, `15.5`, `17.5`) to canonical buckets
    /// so `egui_extras::SvgLoader` reuses cached rasterized textures instead of rasterizing
    /// dozens of nearly-identical SVG sizes on the CPU.
    #[inline]
    fn canonical_size(size: f32) -> f32 {
        if size <= 12.5 {
            12.0
        } else if size <= 14.75 {
            14.0
        } else if size <= 16.75 {
            16.0
        } else if size <= 18.75 {
            18.0
        } else if size <= 21.5 {
            20.0
        } else if size <= 25.0 {
            24.0
        } else if size <= 28.0 {
            26.0
        } else {
            size.round()
        }
    }

    pub fn widget(self, size: f32, tint: Color32) -> Image<'static> {
        let snapped = Self::canonical_size(size);
        Image::new(self.image_source())
            .fit_to_exact_size(Vec2::splat(snapped))
            .tint(tint)
    }
}
