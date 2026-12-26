mod app;
mod paths;
mod settings;
mod theme;
mod viewer;
mod widgets;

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
        CancelExport,
        RevealExports,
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
        ToggleLightbox,
        ExitFocus,
        QuitApp
    ]
);

struct LaunchArgs {
    /// Photos / folders to open; `None` reopens the last session.
    inputs: Option<Vec<PathBuf>>,
    out: Option<PathBuf>,
}

fn parse_args(args: impl Iterator<Item = String>) -> LaunchArgs {
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut out = None;
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--folder" | "-f" => inputs.extend(args.next().map(PathBuf::from)),
            "--out" | "-o" => out = args.next().map(PathBuf::from),
            // macOS may append `-psn_…` when launched from Finder on older systems.
            other if other.starts_with('-') => {}
            other => inputs.push(PathBuf::from(other)),
        }
    }
    LaunchArgs { inputs: (!inputs.is_empty()).then_some(inputs), out }
}

/// Bindings shared by every key context: commands that make sense even while
/// typing in a field or viewing the original.
const GLOBAL_CONTEXTS: [&str; 4] = ["Platen", "PlatenInput", "PlatenLightbox", "PlatenViewer"];

fn key_bindings() -> Vec<KeyBinding> {
    let mut bindings = vec![
        // Main framing context.
        KeyBinding::new("left", PrevPhoto, Some("Platen")),
        KeyBinding::new("up", PrevPhoto, Some("Platen")),
        KeyBinding::new("k", PrevPhoto, Some("Platen")),
        KeyBinding::new("right", NextPhoto, Some("Platen")),
        KeyBinding::new("down", NextPhoto, Some("Platen")),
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
        KeyBinding::new("l", ToggleLightbox, Some("Platen")),
        // Light table: no mat shortcuts, their effect would be invisible.
        KeyBinding::new("l", ToggleLightbox, Some("PlatenLightbox")),
        KeyBinding::new("escape", ToggleLightbox, Some("PlatenLightbox")),
        KeyBinding::new("left", PrevPhoto, Some("PlatenLightbox")),
        KeyBinding::new("up", PrevPhoto, Some("PlatenLightbox")),
        KeyBinding::new("k", PrevPhoto, Some("PlatenLightbox")),
        KeyBinding::new("right", NextPhoto, Some("PlatenLightbox")),
        KeyBinding::new("down", NextPhoto, Some("PlatenLightbox")),
        KeyBinding::new("j", NextPhoto, Some("PlatenLightbox")),
        KeyBinding::new("tab", ToggleFocus, Some("PlatenLightbox")),
        KeyBinding::new("space", OpenViewer, Some("PlatenLightbox")),
        // Text input focused: single-letter shortcuts go to the field; Esc leaves it.
        KeyBinding::new("escape", BlurInput, Some("PlatenInput")),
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
    ];
    for ctx in GLOBAL_CONTEXTS {
        bindings.extend([
            KeyBinding::new("cmd-e", ExportCurrent, Some(ctx)),
            KeyBinding::new("cmd-shift-e", ExportAll, Some(ctx)),
            KeyBinding::new("cmd-.", CancelExport, Some(ctx)),
            KeyBinding::new("cmd-o", OpenPaths, Some(ctx)),
            KeyBinding::new("cmd-shift-o", OpenFolder, Some(ctx)),
            KeyBinding::new("cmd-q", QuitApp, Some(ctx)),
        ]);
    }
    bindings
}

fn menus() -> Vec<Menu> {
    vec![
        Menu::new("Platen").items(vec![
            MenuItem::action("打开照片或文件夹…", OpenPaths),
            MenuItem::action("打开照片…", OpenPhotos),
            MenuItem::action("打开文件夹…", OpenFolder),
            MenuItem::separator(),
            MenuItem::action("查看原图", OpenViewer),
            MenuItem::separator(),
            MenuItem::action("导出当前", ExportCurrent),
            MenuItem::action("导出全部", ExportAll),
            MenuItem::action("取消导出", CancelExport),
            MenuItem::action("在访达中打开导出目录", RevealExports),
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
            MenuItem::action("灯箱", ToggleLightbox),
            MenuItem::action("专注预览", ToggleFocus),
        ]),
    ]
}

fn main() {
    let LaunchArgs { inputs, out } = parse_args(std::env::args().skip(1));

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
            cx.bind_keys(key_bindings());
            cx.set_menus(menus());

            let bounds = Bounds::centered(None, size(px(1480.), px(920.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // Filmstrip + inspector + a usable canvas.
                window_min_size: Some(size(px(980.), px(640.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Platen".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(18.), px(18.))),
                }),
                app_owns_titlebar_drag: true,
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                let (inputs, out) = (inputs.clone(), out.clone());
                cx.new(|cx| PlatenApp::new(inputs, out, window, cx))
            })
            .detach_and_log_err(cx);
        });
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui_kit's glob re-exports its own `test` attribute.
    use super::{key_bindings, parse_args, LaunchArgs, GLOBAL_CONTEXTS};
    use std::path::PathBuf;

    fn args(list: &[&str]) -> LaunchArgs {
        parse_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn launch_args_accept_flags_and_several_positionals() {
        let a = args(&["--folder", "/p", "a.jpg", "-o", "/out", "b.jpg", "-psn_0_1"]);
        assert_eq!(a.inputs, Some(vec![PathBuf::from("/p"), PathBuf::from("a.jpg"), PathBuf::from("b.jpg")]));
        assert_eq!(a.out, Some(PathBuf::from("/out")));
        let none = args(&[]);
        assert!(none.inputs.is_none() && none.out.is_none());
    }

    #[test]
    fn global_commands_are_bound_in_every_context() {
        let bindings = key_bindings();
        for ctx in GLOBAL_CONTEXTS {
            for key in ["cmd-e", "cmd-shift-e", "cmd-.", "cmd-o", "cmd-shift-o", "cmd-q"] {
                let count = bindings
                    .iter()
                    .filter(|b| {
                        let keys: Vec<String> = b.keystrokes().iter().map(|k| k.unparse(gpui_kit::OperatingSystem::Mac)).collect();
                        keys.join(" ") == key
                            && b.predicate().is_some_and(|p| p.to_string() == ctx)
                    })
                    .count();
                assert_eq!(count, 1, "{key} in {ctx}");
            }
        }
    }
}
