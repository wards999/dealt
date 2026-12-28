#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod images;
mod keychain;
mod state;
mod update;

use mailcore::html::is_external_link;
use state::{App, IMAGE_BASE};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Emitter, Manager, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

fn main() {
    commands::remove_opened_files();
    update::clean_up();
    let app = Arc::new(App::new().expect("the network library starts"));
    let pictures = app.clone();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app.clone())
        .register_asynchronous_uri_scheme_protocol("mailimg", move |_, request, responder| {
            let (app, path) = (pictures.clone(), request.uri().path().to_string());
            tauri::async_runtime::spawn(async move { responder.respond(images::respond(app, path).await) });
        })
        .invoke_handler(tauri::generate_handler![
            commands::start,
            commands::status,
            commands::open_sample,
            commands::choose_client_file,
            commands::sign_in,
            commands::cancel_sign_in,
            commands::sign_out,
            commands::reopen,
            commands::open_first,
            commands::check_outlook,
            commands::open_page,
            commands::version,
            commands::check_update,
            commands::install_update,
            commands::list,
            commands::peek,
            commands::home,
            commands::sort_thread,
            commands::sort_sender,
            commands::labels,
            commands::used_labels,
            commands::set_label_color,
            commands::create_label,
            commands::inbox_counts,
            commands::announce,
            commands::open_thread,
            commands::message_body,
            commands::sender_images,
            commands::safe_senders,
            commands::quoted_body,
            commands::act,
            commands::save_attachment,
            commands::attach_files,
            commands::drop_files,
            commands::template,
            commands::set_writing,
            commands::preview,
            commands::send,
            commands::undo_send,
            commands::attachment_picture,
            commands::save_all,
            commands::open_attachment,
            commands::add_file,
            commands::save_draft,
            commands::delete_draft,
            commands::open_draft,
            commands::finish_closing,
            commands::load_layout,
            commands::save_layout,
            commands::load_look,
            commands::save_look,
            commands::apply_look,
        ])
        .setup(|tauri| {
            let handle = tauri.handle().clone();
            WebviewWindowBuilder::new(tauri, "main", WebviewUrl::App("index.html".into()))
                .title("Dealt")
                .inner_size(1240.0, 820.0)
                .min_inner_size(720.0, 480.0)
                // Keeps the page's cache and storage in memory only.
                .incognito(true)
                // The page handles files dropped on it, and never sees their paths.
                .disable_drag_drop_handler()
                .on_navigation(is_own_page)
                // Links in mail ask for a new window; the system browser gets them.
                .on_new_window(move |url, _| {
                    open_link(&handle, &url);
                    NewWindowResponse::Deny
                })
                .build()?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let handle = window.app_handle();
                if !may_close(handle) {
                    api.prevent_close();
                    close(handle);
                }
            }
        });

    #[cfg(target_os = "macos")]
    let builder = builder.menu(mac_menu).on_menu_event(|handle, event| {
        if event.id() == "quit" {
            close(handle);
        }
    });

    builder.build(tauri::generate_context!()).expect("the app starts").run(move |_, event| {
        if let tauri::RunEvent::Exit = event {
            commands::remove_opened_files();
            if app.restart.load(Ordering::SeqCst) {
                update::start_new();
            }
        }
    });
}

fn is_own_page(url: &Url) -> bool {
    match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        "http" | "https" => url.host_str() == Some("tauri.localhost"),
        // The sandboxed frames that show mail.
        "about" => true,
        _ => false,
    }
}

fn open_link(handle: &AppHandle, url: &Url) {
    if !is_external_link(url.as_str()) {
        return;
    }
    if url.scheme() == "mailto" {
        let _ = handle.emit("mailto", url.as_str());
    } else {
        let _ = open::that_detached(url.as_str());
    }
}

fn may_close(handle: &AppHandle) -> bool {
    let app = handle.state::<Arc<App>>();
    app.outbox.is_idle() && !app.writing.load(Ordering::SeqCst)
}

/// How long the page gets to store what is being written before asking.
const CLOSING_LIMIT: Duration = Duration::from_secs(10);

/// Gives messages still held for undo back to the page. Closing the app must
/// never send one: it may be how somebody tries to stop it.
fn stop_held(handle: &AppHandle) -> bool {
    let held = handle.state::<Arc<App>>().outbox.stop_all();
    if held.is_empty() {
        return false;
    }
    let _ = handle.emit("not-sent", held);
    true
}

/// Closes the app without losing a message: has the page store one being written.
fn close(handle: &AppHandle) {
    if stop_held(handle) {
        return;
    }
    let app = handle.state::<Arc<App>>().inner().clone();
    if !app.writing.load(Ordering::SeqCst) {
        return finish(handle);
    }
    let attempt = app.close_attempt.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = handle.emit("save-drafts", ());
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CLOSING_LIMIT).await;
        if app.close_attempt.load(Ordering::SeqCst) == attempt {
            finish_closing(&handle, false);
        }
    });
}

/// Leaves when everything is stored, and otherwise asks first.
fn finish_closing(handle: &AppHandle, saved: bool) {
    // Answers the reminder above as well.
    handle.state::<Arc<App>>().close_attempt.fetch_add(1, Ordering::SeqCst);
    if saved {
        return finish(handle);
    }
    let handle = handle.clone();
    let mut dialog = handle
        .dialog()
        .message("The message you are writing could not be saved to Drafts and will be lost.")
        .title("Close the app?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Discard and close".into(), "Keep writing".into()));
    if let Some(window) = handle.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    dialog.show(move |discard| {
        if discard {
            finish(&handle);
        }
    });
}

fn finish(handle: &AppHandle) {
    if stop_held(handle) {
        return;
    }
    let app = handle.state::<Arc<App>>();
    if app.outbox.is_idle() {
        handle.exit(0);
        return;
    }
    if let Some(window) = handle.get_webview_window("main") {
        let _ = window.hide();
    }
    app.closing.store(true, Ordering::SeqCst);
}

/// When closing waited for a message: leave once all are out, or come back and
/// show what went wrong.
fn after_send(handle: &AppHandle, app: &App, failed: bool) {
    if !app.closing.load(Ordering::SeqCst) {
        return;
    }
    if failed {
        app.closing.store(false, Ordering::SeqCst);
        if let Some(window) = handle.get_webview_window("main") {
            let _ = window.show();
            let _ = window.set_focus();
        }
    } else if app.outbox.is_idle() {
        handle.exit(0);
    }
}

/// The standard menu, except that Quit goes through `close`: the system's own
/// Quit would end the app with a message still held for undo.
#[cfg(target_os = "macos")]
fn mac_menu(handle: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
    let quit = MenuItemBuilder::with_id("quit", "Quit Dealt").accelerator("Cmd+Q").build(handle)?;
    let app = SubmenuBuilder::new(handle, "Dealt")
        .about(None)
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .item(&quit)
        .build()?;
    let edit = SubmenuBuilder::new(handle, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let window = SubmenuBuilder::new(handle, "Window").minimize().fullscreen().build()?;
    MenuBuilder::new(handle).items(&[&app, &edit, &window]).build()
}
