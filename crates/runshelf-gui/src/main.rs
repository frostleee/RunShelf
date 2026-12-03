mod app;
mod backend;
mod log_view;
mod snapshot;
mod theme;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|s| s == "--snapshot") {
        let path = args.get(2).expect("--snapshot requires an output PNG path");
        let state = args.get(3).map(String::as_str).unwrap_or("ready");
        let width = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(1280);
        let height = args.get(5).and_then(|v| v.parse().ok()).unwrap_or(800);
        let zoom = args.get(6).and_then(|v| v.parse().ok()).unwrap_or(1.0);
        snapshot::write(std::path::Path::new(path), state, width, height, zoom)
            .expect("Snapshot failed");
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("RunShelf")
            .with_inner_size([1220.0, 850.0])
            .with_min_inner_size([800.0, 650.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "RunShelf",
        options,
        Box::new(|cc| Ok(Box::new(app::RunShelfApp::new(cc)))),
    )
}
