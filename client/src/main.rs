//! Wall-panel client. Polls the hub for its view, lays it out, and sends
//! commands when the user taps something.
//!
//! Usage: panel-client <hub-url> <panel-id> [width height]

mod layout;
mod net;
mod picture;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::bail;
use slint::{Color, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel, Weak};

slint::include_modules!();

/// Poll interval. The hub refreshes metrics on its own timer, so this only
/// controls how quickly view changes appear.
const POLL: Duration = Duration::from_secs(5);
/// Height reserved at the bottom for the status line.
const STATUS_BAR_H: f32 = 24.0;

/// Message from the poller to the UI thread.
struct Update {
    frame: layout::Frame,
    /// Assets fetched since the last update, decoded.
    pictures: Vec<(String, SharedPixelBuffer<Rgba8Pixel>)>,
}

thread_local! {
    /// Actions for the frame on screen. Only touched on the UI thread.
    static ACTIONS: RefCell<Vec<layout::Action>> = const { RefCell::new(Vec::new()) };
    /// Decoded assets by ID. Only touched on the UI thread.
    static PICTURES: RefCell<HashMap<String, Image>> = RefCell::new(HashMap::new());
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (hub_url, panel) = match args.as_slice() {
        [url, panel, ..] => (url.clone(), panel.clone()),
        _ => bail!("usage: panel-client <hub-url> <panel-id> [width height]"),
    };
    let (width, height) = match args.get(2..4) {
        Some([w, h]) => (w.parse::<f32>()?, h.parse::<f32>()?),
        _ => (1280.0, 800.0),
    };

    let ui = App::new()?;
    ui.window().set_size(slint::LogicalSize::new(width, height));
    ui.set_status("waiting for hub".into());

    let hub = net::Hub::new(hub_url, panel);
    let (refresh_tx, refresh_rx) = mpsc::channel::<()>();

    ui.on_activate({
        let hub = hub.clone();
        let refresh_tx = refresh_tx.clone();
        move |index| {
            let action = usize::try_from(index)
                .ok()
                .and_then(|i| ACTIONS.with(|a| a.borrow().get(i).cloned()));
            let Some(action) = action else { return };
            let hub = hub.clone();
            let refresh_tx = refresh_tx.clone();
            std::thread::spawn(move || {
                if let Err(e) = hub.send(&action.command_id, action.args) {
                    eprintln!("{e:#}");
                }
                // Fetch the view again right away so the change shows up.
                let _ = refresh_tx.send(());
            });
        }
    });

    let weak: Weak<App> = ui.as_weak();
    std::thread::spawn(move || {
        let mut etag: Option<String> = None;
        // Asset IDs already fetched, or failed. Failed ones are not retried until restart.
        let mut seen_pictures: HashSet<String> = HashSet::new();
        loop {
            let outcome = match hub.fetch(etag.as_deref()) {
                Ok(net::Fetched::Unchanged) => Ok(None),
                Ok(net::Fetched::Updated { view, etag: tag }) => {
                    etag = tag;
                    let frame = layout::layout(&view, width, height - STATUS_BAR_H);
                    let mut pictures = Vec::new();
                    for id in frame.tiles.iter().filter_map(|t| t.image.clone()) {
                        if !seen_pictures.insert(id.clone()) {
                            continue;
                        }
                        match hub.fetch_asset(&id).and_then(|b| picture::decode(&b)) {
                            Ok(buf) => pictures.push((id, buf)),
                            Err(e) => eprintln!("asset {id}: {e:#}"),
                        }
                    }
                    Ok(Some(Update { frame, pictures }))
                }
                Err(e) => Err(format!("{e:#}")),
            };
            // Keep the last good frame on failure; the status line says it is stale.
            let status = match &outcome {
                Ok(_) => "live".to_owned(),
                Err(e) => format!("offline, showing last view: {e}"),
            };
            let _ = weak.upgrade_in_event_loop(move |ui| apply(&ui, outcome, status));
            let _ = refresh_rx.recv_timeout(POLL);
        }
    });

    ui.run()?;
    Ok(())
}

fn apply(ui: &App, outcome: Result<Option<Update>, String>, status: String) {
    if let Ok(Some(update)) = outcome {
        PICTURES.with(|p| {
            let mut p = p.borrow_mut();
            for (id, buf) in update.pictures {
                p.insert(id, Image::from_rgba8(buf));
            }
        });
        let items: Vec<Item> = update.frame.tiles.iter().map(to_item).collect();
        ui.set_items(ModelRc::new(VecModel::from(items)));
        ACTIONS.with(|a| *a.borrow_mut() = update.frame.actions);
    }
    ui.set_status(status.into());
}

fn to_item(t: &layout::Tile) -> Item {
    Item {
        kind: t.kind,
        x: t.rect.x,
        y: t.rect.y,
        w: t.rect.w,
        h: t.rect.h,
        color: match t.color {
            Some(c) => Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8),
            None => Color::from_argb_u8(0, 0, 0, 0),
        },
        picture: t
            .image
            .as_ref()
            .and_then(|id| PICTURES.with(|p| p.borrow().get(id).cloned()))
            .unwrap_or_default(),
        fit: t.fit,
        title: t.title.as_str().into(),
        value: t.value.as_str().into(),
        size: t.size,
        status: t.status,
        on: t.on,
        bold: t.bold,
        action: t.action,
    }
}
