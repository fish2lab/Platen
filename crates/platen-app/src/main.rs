mod app;
mod settings;
mod theme;
mod viewer;

use std::path::PathBuf;

use app::PlatenApp;
use gpui_kit::*;

gpui_kit::actions!(
    platen,
    [
        PrevPhoto,
        NextPhoto,
        SetPaper,
        SetRag,
        SetDarkroom,
        CycleStyle,
        ToggleHairline,
        ToggleCaption,
        ExportCurrent,
        ExportAll,
        OpenFolder,
        OpenPhotos,
        OpenPaths,
        OpenViewer,
        ViewerClose,
        ViewerFramed,
        ViewerZoom25,
        ViewerZoom50,
        ViewerZoom100,
        ViewerZoom200,
        BlurInput,
        ToggleFocus,
        ExitFocus,
        QuitApp
    ]
);

fn main() {
    let mut folder: Option<PathBuf> = None;
    let mut export_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--folder" | "-f" => folder = args.next().map(PathBuf::from),
            "--out" | "-o" => export_dir = args.next().map(PathBuf::from),
            other if !other.starts_with('-') && folder.is_none() => {
                folder = Some(PathBuf::from(other))
            }
            _ => {}
        }
    }
    let folder = folder.unwrap_or_else(default_folder);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        // Single-window app: closing the window must not leave a windowless
        // process in the Dock with no way to reopen it.
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            // The component library defaults to Light; Platen's shell is dark.
            {
                use gpui_kit::component::theme::{Theme, ThemeMode};
                Theme::change(ThemeMode::Dark, None, cx);
                Theme::update(cx, |t| {
                    t.foreground = rgb(crate::theme::INK).into();
                    t.muted_foreground = rgb(crate::theme::MUTED).into();
                    t.border = rgb(crate::theme::LINE_STRONG).into();
                    t.input = rgb(crate::theme::LINE_STRONG).into();
                    t.selection = rgba(0xD8C5A366).into();
                    t.caret = rgb(crate::theme::ACCENT).into();
                    t.background = rgb(crate::theme::SHELL).into();
                });
            }
            // Warm the system font database before the first optimistic mat.
            platen_core::typography::prewarm();
            cx.bind_keys([
                // Main framing context.
                KeyBinding::new("left", PrevPhoto, Some("Platen")),
                KeyBinding::new("k", PrevPhoto, Some("Platen")),
                KeyBinding::new("right", NextPhoto, Some("Platen")),
                KeyBinding::new("j", NextPhoto, Some("Platen")),
                KeyBinding::new("1", SetPaper, Some("Platen")),
                KeyBinding::new("2", SetRag, Some("Platen")),
                KeyBinding::new("3", SetDarkroom, Some("Platen")),
                KeyBinding::new("b", CycleStyle, Some("Platen")),
                KeyBinding::new("h", ToggleHairline, Some("Platen")),
                KeyBinding::new("c", ToggleCaption, Some("Platen")),
                KeyBinding::new("tab", ToggleFocus, Some("Platen")),
                KeyBinding::new("escape", ExitFocus, Some("Platen")),
                KeyBinding::new("space", OpenViewer, Some("Platen")),
                KeyBinding::new("cmd-e", ExportCurrent, Some("Platen")),
                KeyBinding::new("cmd-shift-e", ExportAll, Some("Platen")),
                KeyBinding::new("cmd-o", OpenPaths, Some("Platen")),
                KeyBinding::new("cmd-shift-o", OpenFolder, Some("Platen")),
                KeyBinding::new("cmd-q", QuitApp, Some("Platen")),
                // Text input focused: disable single-letter shortcuts, keep Esc/commands.
                KeyBinding::new("escape", BlurInput, Some("PlatenInput")),
                KeyBinding::new("cmd-q", QuitApp, Some("PlatenInput")),
                KeyBinding::new("cmd-o", OpenPaths, Some("PlatenInput")),
                KeyBinding::new("cmd-e", ExportCurrent, Some("PlatenInput")),
                KeyBinding::new("cmd-shift-e", ExportAll, Some("PlatenInput")),
                // Original-image viewer.
                KeyBinding::new("escape", ViewerClose, Some("PlatenViewer")),
                KeyBinding::new("z", ViewerClose, Some("PlatenViewer")),
                KeyBinding::new("space", ViewerClose, Some("PlatenViewer")),
                KeyBinding::new("left", PrevPhoto, Some("PlatenViewer")),
                KeyBinding::new("k", PrevPhoto, Some("PlatenViewer")),
                KeyBinding::new("right", NextPhoto, Some("PlatenViewer")),
                KeyBinding::new("j", NextPhoto, Some("PlatenViewer")),
                KeyBinding::new("0", ViewerFramed, Some("PlatenViewer")),
                KeyBinding::new("1", ViewerZoom25, Some("PlatenViewer")),
                KeyBinding::new("2", ViewerZoom50, Some("PlatenViewer")),
                KeyBinding::new("3", ViewerZoom100, Some("PlatenViewer")),
                KeyBinding::new("4", ViewerZoom200, Some("PlatenViewer")),
                KeyBinding::new("cmd-q", QuitApp, Some("PlatenViewer")),
                KeyBinding::new("cmd-o", OpenPaths, Some("PlatenViewer")),
                KeyBinding::new("cmd-e", ExportCurrent, Some("PlatenViewer")),
                KeyBinding::new("cmd-shift-e", ExportAll, Some("PlatenViewer")),
            ]);
            cx.set_menus(vec![
                Menu::new("Platen").items(vec![
                    MenuItem::action("打开照片或文件夹…", OpenPaths),
                    MenuItem::action("打开照片…", OpenPhotos),
                    MenuItem::action("打开文件夹…", OpenFolder),
                    MenuItem::separator(),
                    MenuItem::action("查看原图", OpenViewer),
                    MenuItem::separator(),
                    MenuItem::action("导出当前", ExportCurrent),
                    MenuItem::action("导出全部", ExportAll),
                    MenuItem::separator(),
                    MenuItem::action("退出 Platen", QuitApp),
                ]),
                Menu::new("显示").items(vec![
                    MenuItem::action("上一张", PrevPhoto),
                    MenuItem::action("下一张", NextPhoto),
                    MenuItem::separator(),
                    MenuItem::action("档案纸白", SetPaper),
                    MenuItem::action("棉浆暖白", SetRag),
                    MenuItem::action("暗房炭黑", SetDarkroom),
                    MenuItem::separator(),
                    MenuItem::action("切换版式", CycleStyle),
                    MenuItem::action("切换细线", ToggleHairline),
                    MenuItem::action("切换题注", ToggleCaption),
                    MenuItem::action("专注预览", ToggleFocus),
                ]),
            ]);

            let bounds = Bounds::centered(None, size(px(1480.), px(920.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Platen".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(18.), px(18.))),
                }),
                app_owns_titlebar_drag: true,
                ..Default::default()
            };
            let cli_out = export_dir.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                let folder = folder.clone();
                let cli_out = cli_out.clone();
                cx.new(|cx| PlatenApp::new(folder, cli_out, window, cx))
            })
            .detach_and_log_err(cx);
        });
}

/// Folder to open when none is given: `./test` during development, the
/// user's Pictures folder when launched from Finder (whose working directory
/// is `/`), otherwise the working directory.
fn default_folder() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let dev = cwd.join("test");
    if dev.is_dir() {
        return dev;
    }
    if cwd.parent().is_none()
        && let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            let pictures = home.join("Pictures");
            return if pictures.is_dir() { pictures } else { home };
        }
    cwd
}
