use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib, pango};
use libadwaita as adw;
use adw::prelude::*;

use crate::config::AppConfig;
use crate::engine;
use crate::manager::{AppState, TorrentSnapshot};

/// Widgets of a single torrent row, kept around so they can be updated in place.
struct TorrentRow {
    row: gtk::ListBoxRow,
    name: gtk::Label,
    status: gtk::Label,
    progress: gtk::ProgressBar,
    percent: gtk::Label,
    speed: gtk::Label,
    peers: gtk::Label,
}

/// Build and run the GTK4 application. Blocks until the window is closed.
pub fn run(state: Arc<AppState>, handle: tokio::runtime::Handle) -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id("com.github.sapo534.OxyTorrent")
        .build();

    app.connect_activate(move |app| {
        if app.active_window().is_some() {
            return;
        }
        build_window(app, Arc::clone(&state), handle.clone());
    });

    app.run()
}

fn build_window(app: &adw::Application, state: Arc<AppState>, handle: tokio::runtime::Handle) {
    let builder = gtk::Builder::from_string(include_str!("../ui/appwindow.ui"));

    let window: adw::ApplicationWindow = builder.object("window").expect("missing window");
    window.set_application(Some(app));

    let main_stack: adw::ViewStack = builder.object("main_stack").expect("missing main_stack");
    main_stack.set_visible_child_name("downloads");

    let list: gtk::ListBox = builder.object("torrent_list").expect("missing torrent_list");
    let stack: gtk::Stack = builder
        .object("downloads_stack")
        .expect("missing downloads_stack");
    let empty_page: adw::StatusPage = builder.object("empty_page").expect("missing empty_page");
    let scroller: gtk::ScrolledWindow = builder
        .object("torrent_scroller")
        .expect("missing torrent_scroller");
    let add_button: gtk::Button = builder.object("add_torrent").expect("missing add_torrent");
    let change_button: gtk::Button = builder
        .object("change_dir_button")
        .expect("missing change_dir_button");
    let dir_row: adw::ActionRow = builder
        .object("download_dir_row")
        .expect("missing download_dir_row");
    let theme_switch: gtk::Switch = builder.object("theme_switch").expect("missing theme_switch");

    dir_row.set_subtitle(&state.download_dir.lock().unwrap().clone());

    // Manual dark/light switch, independent of the system preference.
    let style_manager = adw::StyleManager::default();
    style_manager.set_color_scheme(adw::ColorScheme::ForceLight);
    theme_switch.connect_active_notify(move |switch| {
        let scheme = if switch.is_active() {
            adw::ColorScheme::ForceDark
        } else {
            adw::ColorScheme::ForceLight
        };
        style_manager.set_color_scheme(scheme);
    });

    add_button.connect_clicked({
        let window = window.clone();
        let state = Arc::clone(&state);
        let handle = handle.clone();
        move |_| {
            let dialog = gtk::FileDialog::builder()
                .title("Open torrent")
                .modal(true)
                .build();

            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Torrent files"));
            filter.add_pattern("*.torrent");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));

            let state = Arc::clone(&state);
            let handle = handle.clone();
            dialog.open(Some(&window), gio::Cancellable::NONE, move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };
                match std::fs::read(&path) {
                    Ok(data) => {
                        let state = Arc::clone(&state);
                        handle.spawn(async move {
                            if let Err(e) = engine::start_torrent(data, state).await {
                                eprintln!("failed to add torrent: {e}");
                            }
                        });
                    }
                    Err(e) => eprintln!("failed to read torrent: {e}"),
                }
            });
        }
    });

    change_button.connect_clicked({
        let window = window.clone();
        let state = Arc::clone(&state);
        let dir_row = dir_row.clone();
        move |_| {
            let dialog = gtk::FileDialog::builder()
                .title("Choose download directory")
                .modal(true)
                .build();

            let state = Arc::clone(&state);
            let dir_row = dir_row.clone();
            dialog.select_folder(Some(&window), gio::Cancellable::NONE, move |result| {
                let Ok(folder) = result else { return };
                let Some(path) = folder.path() else { return };
                let path = path.display().to_string();
                *state.download_dir.lock().unwrap() = path.clone();
                AppConfig { download_dir: path.clone() }.save();
                dir_row.set_subtitle(&path);
            });
        }
    });

    let mut rows: HashMap<u32, TorrentRow> = HashMap::new();
    refresh(&state, &list, &mut rows, &stack, &empty_page, &scroller);

    let refresh_state = Arc::clone(&state);
    let refresh_list = list.clone();
    glib::timeout_add_local(Duration::from_secs(1), move || {
        refresh(
            &refresh_state,
            &refresh_list,
            &mut rows,
            &stack,
            &empty_page,
            &scroller,
        );
        glib::ControlFlow::Continue
    });

    window.present();
}

/// Reconcile the list box with the current torrent snapshots.
fn refresh(
    state: &Arc<AppState>,
    list: &gtk::ListBox,
    rows: &mut HashMap<u32, TorrentRow>,
    stack: &gtk::Stack,
    empty_page: &adw::StatusPage,
    scroller: &gtk::ScrolledWindow,
) {
    let snapshots: Vec<TorrentSnapshot> = state
        .torrents
        .lock()
        .unwrap()
        .iter()
        .map(|manager| manager.get_ui_data())
        .collect();

    let mut seen = HashSet::new();
    for snapshot in &snapshots {
        seen.insert(snapshot.id);
        match rows.get_mut(&snapshot.id) {
            Some(row) => update_row(row, snapshot),
            None => {
                let row = build_row(snapshot.id, Arc::clone(state));
                update_row(&row, snapshot);
                list.append(&row.row);
                rows.insert(snapshot.id, row);
            }
        }
    }

    rows.retain(|id, row| {
        if seen.contains(id) {
            true
        } else {
            list.remove(&row.row);
            false
        }
    });

    if rows.is_empty() {
        stack.set_visible_child(empty_page);
    } else {
        stack.set_visible_child(scroller);
    }
}

fn update_row(row: &TorrentRow, data: &TorrentSnapshot) {
    row.name.set_label(&data.name);
    row.status.set_label(data.status);
    row.progress.set_fraction((data.progress / 100.0) as f64);
    row.percent.set_label(&format!("{:.0}%", data.progress));
    row.speed.set_label(&data.speed);
    row.peers.set_label(&format!("{} peers", data.peers));
}

fn build_row(id: u32, state: Arc<AppState>) -> TorrentRow {
    let row = gtk::ListBoxRow::builder().activatable(false).build();
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    root.set_margin_top(12);
    root.set_margin_bottom(12);
    root.set_margin_start(18);
    root.set_margin_end(18);

    let name_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    name_box.set_hexpand(true);
    name_box.set_valign(gtk::Align::Center);
    let name = gtk::Label::new(None);
    name.set_xalign(0.0);
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.add_css_class("heading");
    let status = gtk::Label::new(None);
    status.set_xalign(0.0);
    status.add_css_class("caption");
    status.add_css_class("dim-label");
    name_box.append(&name);
    name_box.append(&status);

    let progress_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    progress_box.set_size_request(200, -1);
    progress_box.set_valign(gtk::Align::Center);
    let progress = gtk::ProgressBar::new();
    progress.set_show_text(false);
    let percent = gtk::Label::new(None);
    percent.set_xalign(0.0);
    percent.add_css_class("caption");
    percent.add_css_class("dim-label");
    progress_box.append(&progress);
    progress_box.append(&percent);

    let stats_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    stats_box.set_size_request(110, -1);
    stats_box.set_valign(gtk::Align::Center);
    let speed = gtk::Label::new(None);
    speed.set_xalign(0.0);
    speed.add_css_class("numeric");
    let peers = gtk::Label::new(None);
    peers.set_xalign(0.0);
    peers.add_css_class("caption");
    peers.add_css_class("dim-label");
    stats_box.append(&speed);
    stats_box.append(&peers);

    let delete = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Remove torrent")
        .valign(gtk::Align::Center)
        .build();
    delete.add_css_class("flat");
    delete.connect_clicked(move |_| remove_torrent(&state, id));

    root.append(&name_box);
    root.append(&progress_box);
    root.append(&stats_box);
    root.append(&delete);
    row.set_child(Some(&root));

    TorrentRow { row, name, status, progress, percent, speed, peers }
}

/// Stop and forget a torrent, removing its data and session file.
fn remove_torrent(state: &Arc<AppState>, id: u32) {
    let removed = {
        let mut torrents = state.torrents.lock().unwrap();
        torrents
            .iter()
            .position(|manager| manager.id == id)
            .map(|pos| torrents.remove(pos))
    };
    if let Some(manager) = removed {
        manager.cancel.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_file(&manager.save_path);
        let _ = std::fs::remove_file(&manager.session_path);
    }
}
