use anyhow::Result;
use eframe::egui;
pub fn icon() -> Result<egui::IconData> {
    let tree = resvg::usvg::Tree::from_data(include_bytes!("rimescope.svg"), &Default::default())?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(256, 256)
        .ok_or_else(|| anyhow::anyhow!("icon allocation failed"))?;
    resvg::render(&tree, Default::default(), &mut pixmap.as_mut());
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Ok(egui::IconData {
        width: 256,
        height: 256,
        rgba,
    })
}
pub(crate) fn show(
    messages: Vec<rerun::external::re_log_msg::LogMsg>,
    source: &std::path::Path,
) -> Result<()> {
    feed(messages.into_iter().map(Ok), source)
}
pub fn reopen(source: &std::path::Path) -> Result<()> {
    let reader = std::io::BufReader::new(std::fs::File::open(source)?);
    let messages = re_log_encoding::rrd::DecoderApp::decode_eager(reader)?;
    feed(messages.map(|r| r.map_err(Into::into)), source)
}
fn feed(
    messages: impl Iterator<Item = Result<rerun::external::re_log_msg::LogMsg>> + Send + 'static,
    source: &std::path::Path,
) -> Result<()> {
    let token = re_viewer::MainThreadToken::i_promise_i_am_on_the_main_thread();
    let runtime = tokio::runtime::Runtime::new()?;
    let (tx, rx) = re_log_channel::log_channel(re_log_channel::LogSource::File {
        path: source.to_path_buf(),
    });
    // The receiver is drained by the event loop. Sending a whole recording
    // synchronously here deadlocks once the channel's byte quota is reached.
    let sender = std::thread::Builder::new()
        .name("recording-feed".into())
        .spawn(move || -> Result<()> {
            for message in messages {
                if tx.send(message?.into()).is_err() {
                    break;
                }
            }
            Ok(())
        })?;
    let mut options = re_viewer::native::eframe_options(None);
    options.viewport = egui::ViewportBuilder::default()
        .with_icon(icon()?)
        .with_app_id("RimeScope")
        .with_title("RimeScope")
        .with_inner_size([1540., 990.])
        .with_min_inner_size([720., 520.])
        .with_decorations(true);
    let result = eframe::run_native(
        "RimeScope",
        options,
        Box::new(move |cc| {
            re_viewer::customize_eframe_and_setup_renderer(cc)?;
            let mut opts = re_viewer::StartupOptions {
                persist_state: false,
                check_for_updates_on_startup: Some(false),
                ..Default::default()
            };
            opts.panel_state_overrides.top = Some(rerun::blueprint::components::PanelState::Hidden);
            let mut app = re_viewer::App::new(
                token,
                re_build_info::cargo_build_info!(),
                re_viewer::AppEnvironment::Custom("RimeScope".into()),
                opts,
                cc,
                None,
                re_viewer::AsyncRuntimeHandle::new_native(runtime.handle().clone()),
            );
            app.app_options_mut().custom_window_decorations = false;
            if app.agent_panel_open() {
                app.toggle_agent_panel();
            }
            app.add_log_receiver(rx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"));
    sender
        .join()
        .map_err(|_| anyhow::anyhow!("recording feed panicked"))??;
    result
}
