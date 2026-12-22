use cyri_ipc::{Request, Response, socket::Socket};
use gtk4::{ApplicationWindow, Box as GtkBox, Button, Entry, Label, Orientation, gdk, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use infoprober::{Document, Entry as ProbeEntry, Value};

const SNAPSHOT_DIR: &str = "/var/lib/cynager/desktop";
const SNAPSHOT_PATH: &str = "/var/lib/cynager/desktop/snapshot.probe";

const DIALOG_W: i32 = 440;
const DIALOG_H: i32 = 170;

/// Opens the centered "save desktop layout" dialog.
pub fn open_save_dialog(app: &gtk4::Application, monitor: Option<gdk::Monitor>) {
    let win = ApplicationWindow::builder()
        .application(app)
        .title("cosSSDSaveLayout")
        .build();

    win.init_layer_shell();
    win.set_namespace(Some("shell-side-decorations-savelayout"));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(KeyboardMode::Exclusive);
    win.remove_css_class("background");
    win.set_anchor(Edge::Top, true);
    win.set_anchor(Edge::Left, true);
    win.set_exclusive_zone(-1);
    win.set_default_size(DIALOG_W, DIALOG_H);

    let (mx, my, mw, mh) = monitor
        .as_ref()
        .map(|m| {
            let g = m.geometry();
            (g.x(), g.y(), g.width(), g.height())
        })
        .unwrap_or((0, 0, 1920, 1080));
    if let Some(m) = &monitor {
        win.set_monitor(Some(m));
    }
    win.set_margin(Edge::Top, ((mh - DIALOG_H) / 2).max(0));
    win.set_margin(Edge::Left, ((mw - DIALOG_W) / 2).max(0));
    let _ = (mx, my);

    let root = GtkBox::new(Orientation::Vertical, 12);
    root.set_css_classes(&["capDialog"]);
    root.set_size_request(DIALOG_W, DIALOG_H);

    let label = Label::new(Some("Save snapshot.\nOpen later from altDot Launcher"));
    label.set_margin_start(10);
    label.set_wrap(true);
    label.set_xalign(0.0);
    root.append(&label);

    let entry = Entry::new();
    entry.set_css_classes(&["netPwEntry"]);
    entry.set_placeholder_text(Some("Layout name"));
    root.append(&entry);

    let status = Label::new(None);
    status.set_xalign(0.0);
    status.set_visible(false);
    root.append(&status);

    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_halign(gtk4::Align::End);

    let cancel = Button::with_label("Cancel");
    cancel.set_css_classes(&["netPwBtn"]);

    let save = Button::with_label("Save");
    save.set_css_classes(&["netPwBtn", "netPwConnect"]);
    row.append(&cancel);
    row.append(&save);
    root.append(&row);

    win.set_child(Some(&root));
    win.set_visible(true);
    entry.grab_focus();

    {
        let win = win.clone();
        cancel.connect_clicked(move |_| win.close());
    }

    {
        let win = win.clone();
        let entry = entry.clone();
        let status = status.clone();
        save.connect_clicked(move |_| {
            let name = entry.text().to_string();
            match save_snapshot(&name) {
                Ok(()) => win.close(),
                Err(e) => {
                    status.set_text(&e);
                    status.set_visible(true);
                }
            }
        });
    }

    {
        let win = win.clone();
        let entry_text = entry.clone();
        let status = status.clone();
        entry.connect_activate(move |_| {
            let name = entry_text.text().to_string();
            match save_snapshot(&name) {
                Ok(()) => win.close(),
                Err(e) => {
                    status.set_text(&e);
                    status.set_visible(true);
                }
            }
        });
    }
}

fn section_name(input: &str) -> Option<String> {
    let name: String = input
        .trim()
        .chars()
        .map(|c| if c.is_ascii_whitespace() { '_' } else { c })
        .collect();
    if name.is_empty() || name == "end" {
        None
    } else {
        Some(name)
    }
}

fn clean_key(input: &str) -> String {
    let k: String = input
        .chars()
        .map(|c| {
            if c == ':' || c == '\n' || c == '\r' {
                '_'
            } else {
                c
            }
        })
        .collect();
    let k = k.trim().to_string();
    if k.is_empty() || k.starts_with("//") {
        "app".to_string()
    } else {
        k
    }
}

fn cmdline(pid: Option<i32>, fallback: &str) -> String {
    if let Some(pid) = pid {
        if let Ok(bytes) = std::fs::read(format!("/proc/{pid}/cmdline")) {
            let parts: Vec<String> = bytes
                .split(|b| *b == 0)
                .filter(|p| !p.is_empty())
                .map(|p| String::from_utf8_lossy(p).to_string())
                .collect();
            if !parts.is_empty() {
                return parts.join(" ");
            }
        }
    }
    fallback.to_string()
}

pub fn save_snapshot(input_name: &str) -> Result<(), String> {
    let name = section_name(input_name).ok_or_else(|| "Enter a layout name".to_string())?;

    let mut sock = Socket::connect().map_err(|e| format!("No cyri socket: {e}"))?;
    let windows = match sock.send(Request::Windows) {
        Ok(Ok(Response::Windows(ws))) => ws,
        other => return Err(format!("Could not read windows: {other:?}")),
    };
    let workspaces = match sock.send(Request::Workspaces) {
        Ok(Ok(Response::Workspaces(ws))) => ws,
        other => return Err(format!("Could not read workspaces: {other:?}")),
    };

    let mut apps: Vec<ProbeEntry<'static>> = Vec::new();
    let mut used: Vec<String> = Vec::new();

    for w in windows {
        let Some(wid) = w.workspace_id else { continue };
        let Some(ws) = workspaces.iter().find(|ws| ws.id == wid) else {
            continue;
        };
        let Some(output) = ws.output.clone() else {
            continue;
        };

        let app_id = w.app_id.clone().unwrap_or_else(|| "unknown".to_string());
        let mut key = clean_key(&app_id);
        if used.contains(&key) {
            let mut n = 2;
            while used.contains(&format!("{key}-{n}")) {
                n += 1;
            }
            key = format!("{key}-{n}");
        }
        used.push(key.clone());

        let exec = cmdline(w.pid, &app_id);

        let tiled = !w.is_floating;
        let is_focus = tiled;

        let (px, py) = w.layout.tile_pos_in_workspace_view.unwrap_or((0.0, 0.0));
        let (sw, sh) = w.layout.tile_size;

        let col = if tiled {
            w.layout
                .pos_in_scrolling_layout
                .map(|(c, _)| c.to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };

        let map = vec![
            ProbeEntry::new("exec", Value::from(exec)),
            ProbeEntry::new(
                "focus",
                Value::from(if is_focus { "true" } else { "false" }),
            ),
            ProbeEntry::new("monitor", Value::from(output)),
            ProbeEntry::new(
                "pos",
                Value::from(format!("{}x{}", px.round() as i32, py.round() as i32)),
            ),
            ProbeEntry::new(
                "size",
                Value::from(format!("{}x{}", sw.round() as i32, sh.round() as i32)),
            ),
            ProbeEntry::new("workspace", Value::from(ws.idx.to_string())),
            ProbeEntry::new("col", Value::from(col)),
        ];
        apps.push(ProbeEntry::new(key, Value::Map(map)));
    }

    let mut doc = match std::fs::read_to_string(SNAPSHOT_PATH) {
        Ok(src) => infoprober::parse(&src)
            .map_err(|e| e.to_string())?
            .into_owned(),
        Err(_) => Document::new(),
    };

    let section = doc.section_or_insert(name.clone());
    section.entries = apps;

    doc.validate().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(SNAPSHOT_DIR).map_err(|e| format!("Could not create folder: {e}"))?;
    std::fs::write(SNAPSHOT_PATH, doc.render()).map_err(|e| format!("Could not save: {e}"))?;
    Ok(())
}
