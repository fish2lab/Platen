mod app;
mod theme;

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
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let folder = folder.unwrap_or_else(|| {
        let candidate = cwd.join("test");
        if candidate.is_dir() { candidate } else { cwd.clone() }
    });
    let export_dir = export_dir.unwrap_or_else(|| cwd.join("exports"));

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.bind_keys([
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
                KeyBinding::new("cmd-e", ExportCurrent, Some("Platen")),
                KeyBinding::new("cmd-shift-e", ExportAll, Some("Platen")),
                KeyBinding::new("cmd-o", OpenFolder, Some("Platen")),
                KeyBinding::new("cmd-q", QuitApp, Some("Platen")),
            ]);
            cx.set_menus(vec![
                Menu::new("Platen").items(vec![
                    MenuItem::action("打开文件夹…", OpenFolder),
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
            let export_dir = export_dir.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                let folder = folder.clone();
                let export_dir = export_dir.clone();
                cx.new(|cx| PlatenApp::new(folder, export_dir, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
