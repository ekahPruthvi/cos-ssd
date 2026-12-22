use chrono::Local;
use cyri_ipc::{Action, PositionChange, Request, Response, SizeChange, Workspace, socket::Socket};
use gtk4::Orientation::Horizontal;
use gtk4::{
    ApplicationWindow, Box as GtkBox, Button, GestureDrag, Image, Label, Orientation, Separator,
    gdk, glib, prelude::*,
};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use crate::card::{self, CardSpec};

#[derive(Debug, Clone, PartialEq)]
struct FocusedGeo {
    id: u64,
    x: i32,
    y: i32,
    xsize: i32,
    ysize: i32,
    output: String,
    is_floating: bool,
    app_id: Option<String>,
}

#[derive(Debug)]
enum SsdEvent {
    Focused(FocusedGeo),
    NoFocus,
}

const DRAG_THRESHOLD: f64 = 4.0;
const MIN_RESIZE: i32 = 100;
const CARD_TRIGGER: i32 = 140;

const PROBE_PATH: &str = "/var/lib/cynager/info.probe";
const PANEL_CLOSE_ANIM_MS: u64 = 280;

fn close_panel(
    float_panel: &GtkBox,
    panel_win: &ApplicationWindow,
    btn_float: &Button,
    panel_open: &Rc<Cell<bool>>,
    panel_gen: &Rc<Cell<u32>>,
) {
    panel_open.set(false);
    let token = panel_gen.get().wrapping_add(1);
    panel_gen.set(token);
    float_panel.remove_css_class("ssdFloatPanelOpen");
    btn_float.remove_css_class("ssdFloatActive");

    let panel_win = panel_win.clone();
    let panel_gen = panel_gen.clone();
    glib::timeout_add_local(Duration::from_millis(PANEL_CLOSE_ANIM_MS), move || {
        if panel_gen.get() == token {
            panel_win.set_visible(false);
        }
        glib::ControlFlow::Break
    });
}

fn forces_csd(app_id: Option<&str>) -> bool {
    let Some(id) = app_id else {
        return false;
    };
    let Ok(src) = std::fs::read_to_string(PROBE_PATH) else {
        return false;
    };
    let doc = match infoprober::parse(&src) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[ssd] info.probe: {e}");
            return false;
        }
    };

    doc.get("set", "nocsd")
        .and_then(|v| v.as_map())
        .map_or(false, |apps| {
            apps.iter()
                .any(|e| e.key.eq_ignore_ascii_case(id) && e.value.as_bool() == Some(true))
        })
}

#[allow(dead_code)]
pub fn nocsd_add(app_id: &str) -> std::io::Result<()> {
    use infoprober::{Entry, Value};
    let bad = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);

    let src = std::fs::read_to_string(PROBE_PATH)?;
    let mut doc = infoprober::parse(&src).map_err(|e| bad(e.to_string()))?;

    let set = doc.section_or_insert("set");
    if set.get("nocsd").and_then(|v| v.as_map()).is_none() {
        set.set("nocsd", Vec::<Entry>::new());
    }
    if let Some(Value::Map(apps)) = set.get_mut("nocsd") {
        match apps.iter_mut().find(|e| e.key.eq_ignore_ascii_case(app_id)) {
            Some(e) => e.value = "true".into(),
            None => apps.push(Entry::new(app_id.to_string(), "true")),
        }
    }

    doc.validate().map_err(|e| bad(e.to_string()))?;
    std::fs::write(PROBE_PATH, doc.render())
}

pub fn spawn_shelly_side_decorations(app: &gtk4::Application) {
    crate::minicardstat::init();

    let (tx, rx) = mpsc::channel::<SsdEvent>();
    let rx = Rc::new(RefCell::new(rx));

    let win = ApplicationWindow::builder()
        .application(app)
        .title("cosSSD")
        .build();

    win.init_layer_shell();
    win.set_namespace(Some("shell-side-decorations"));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(gtk4_layer_shell::KeyboardMode::None);
    win.remove_css_class("background");

    win.set_anchor(Edge::Top, true);
    win.set_anchor(Edge::Left, true);
    win.set_exclusive_zone(0);

    win.set_margin(Edge::Top, 0);
    win.set_margin(Edge::Left, 0);

    let ghost_win = ApplicationWindow::builder()
        .application(app)
        .title("cosSSDGhost")
        .build();

    ghost_win.init_layer_shell();
    ghost_win.set_namespace(Some("shell-side-decorations-ghost"));
    ghost_win.set_layer(Layer::Overlay);
    ghost_win.set_keyboard_mode(gtk4_layer_shell::KeyboardMode::None);
    ghost_win.remove_css_class("background");
    ghost_win.set_anchor(Edge::Top, true);
    ghost_win.set_anchor(Edge::Left, true);
    ghost_win.set_exclusive_zone(-1);

    let ghost_box = GtkBox::new(Orientation::Horizontal, 0);
    ghost_box.set_css_classes(&["ssdDragGhost"]);
    ghost_win.set_child(Some(&ghost_box));
    ghost_win.set_visible(false);

    let side_win = ApplicationWindow::builder()
        .application(app)
        .title("cosSSDSide")
        .build();

    side_win.init_layer_shell();
    side_win.set_namespace(Some("shell-side-decorations-side"));
    side_win.set_layer(Layer::Overlay);
    side_win.set_keyboard_mode(gtk4_layer_shell::KeyboardMode::None);
    side_win.remove_css_class("background");
    side_win.set_anchor(Edge::Top, true);
    side_win.set_anchor(Edge::Left, true);
    side_win.set_exclusive_zone(0);
    side_win.set_margin(Edge::Top, 0);
    side_win.set_margin(Edge::Left, 0);

    let side_btn = make_btn(" ", &["ssdSideBtn"]);
    side_btn.set_size_request(24, 24);

    let side_box = GtkBox::new(Orientation::Horizontal, 0);
    side_box.set_css_classes(&["ssdSideBar"]);
    side_box.append(&side_btn);
    side_win.set_child(Some(&side_box));
    side_win.set_visible(false);

    let bar = GtkBox::new(Orientation::Horizontal, 0);
    bar.set_css_classes(&["ssdBar"]);
    bar.set_halign(gtk4::Align::Start);
    bar.set_valign(gtk4::Align::Start);
    bar.set_hexpand(false);
    bar.set_vexpand(false);

    // let hover_btn = make_btn("", &["ssdBtn"]);

    // i am lazy to chnage the button names according to wat tey do

    let btn_close = make_btn(" ", &["ssdBtn", "ssdClose"]);

    let btn_min = make_btn(" ", &["ssdBtn", "ssdMin"]);
    btn_min.set_cursor_from_name(Some("grab"));

    let btn_float = make_btn(" ", &["ssdBtn", "ssdFloat"]);

    bar.append(&btn_close);
    bar.append(&btn_min);
    bar.append(&btn_float);

    win.set_child(Some(&bar));

    let panel_win = ApplicationWindow::builder()
        .application(app)
        .title("cosSSDFloatPanel")
        .build();

    panel_win.init_layer_shell();
    panel_win.set_namespace(Some("shell-side-decorations-float"));
    panel_win.set_layer(Layer::Overlay);
    panel_win.set_keyboard_mode(gtk4_layer_shell::KeyboardMode::None);
    panel_win.remove_css_class("background");
    panel_win.set_anchor(Edge::Top, true);
    panel_win.set_anchor(Edge::Left, true);
    // panel_win.set_exclusive_zone(0);

    let float_panel = GtkBox::new(Orientation::Horizontal, 0);
    float_panel.set_css_classes(&["ssdFloatPanel"]);
    float_panel.set_halign(gtk4::Align::Start);
    float_panel.set_valign(gtk4::Align::Start);
    float_panel.set_size_request(220, 160);

    // let panel_header = GtkBox::new(Orientation::Horizontal, 0);
    // panel_header.set_css_classes(&["ssdFloatHeader"]);
    // panel_header.append(&btn_save_layout);

    let panel_body = GtkBox::new(Orientation::Vertical, 0);
    panel_body.set_css_classes(&["ssdFloatBody"]);
    panel_body.set_vexpand(true);
    panel_body.set_hexpand(true);

    let sides = GtkBox::new(Orientation::Horizontal, 4);
    sides.set_css_classes(&["ssdSides"]);
    sides.set_halign(gtk4::Align::Center);
    sides.set_valign(gtk4::Align::Center);
    sides.set_vexpand(true);
    sides.set_visible(true);

    panel_body.append(&sides);

    float_panel.append(&panel_body);
    // float_panel.append(&panel_header);

    panel_win.set_child(Some(&float_panel));
    panel_win.set_visible(false);

    btn_close.connect_clicked(|_| {
        cyri_action(Action::CloseWindow { id: None });
    });

    let hideges = gtk4::GestureClick::new();

    hideges.set_button(3);

    let barry = win.clone();
    hideges.connect_pressed(move |_, _, _, _| {
        barry.set_visible(false);
        let barry = barry.clone();
        glib::timeout_add_local(Duration::from_secs(2), move || {
            barry.set_visible(true);
            glib::ControlFlow::Break
        });
    });

    bar.add_controller(hideges);

    let panel_open = Rc::new(Cell::new(false));
    let panel_gen: Rc<Cell<u32>> = Rc::new(Cell::new(0));
    let sides_dirty = Rc::new(Cell::new(true));

    {
        let float_panel = float_panel.clone();
        let panel_win_c = panel_win.clone();
        let win_c = win.clone();
        let btn_float_c = btn_float.clone();
        let panel_open = panel_open.clone();
        let panel_gen = panel_gen.clone();
        let sides_dirty = sides_dirty.clone();
        btn_float.connect_clicked(move |_| {
            if panel_open.get() {
                close_panel(
                    &float_panel,
                    &panel_win_c,
                    &btn_float_c,
                    &panel_open,
                    &panel_gen,
                );
                return;
            }
            panel_gen.set(panel_gen.get().wrapping_add(1));
            panel_open.set(true);
            sides_dirty.set(true);
            let top = win_c.margin(Edge::Top) - 8;
            let left = win_c.margin(Edge::Left) - 8;
            panel_win_c.set_margin(Edge::Top, top);
            panel_win_c.set_margin(Edge::Left, left);
            float_panel.remove_css_class("ssdFloatPanelOpen");
            panel_win_c.set_visible(true);
            float_panel.add_css_class("ssdFloatPanelOpen");
            btn_float_c.add_css_class("ssdFloatActive");
        });
    }

    let timendate = GtkBox::new(Orientation::Horizontal, 5);
    timendate.set_hexpand(true);
    timendate.set_halign(gtk4::Align::Center);
    let time = Label::new(Some(""));
    time.set_justify(gtk4::Justification::Center);
    time.set_css_classes(&["ampm"]);
    let ampm = Label::new(Some("cynageOS"));
    ampm.set_css_classes(&["ampm"]);

    timendate.append(&time);
    timendate.append(&ampm);

    glib::timeout_add_local(Duration::from_millis(1200), move || {
        let now = Local::now();
        time.set_text(&now.format("%I:%M").to_string());
        ampm.set_text(&now.format(" %p \t %a, %b %e").to_string());
        glib::ControlFlow::Continue
    });

    win.set_visible(false);

    let latest_geo: Rc<RefCell<Option<FocusedGeo>>> = Rc::new(RefCell::new(None));
    let current_monitor_rc: Rc<RefCell<Option<gdk::Monitor>>> = Rc::new(RefCell::new(None));

    let win_margin_rc: Rc<RefCell<(i32, i32)>> = Rc::new(RefCell::new((0, 0)));

    std::thread::spawn(move || cyri_event_loop(tx));

    {
        let win_weak = win.downgrade();
        let ghost_win_weak = ghost_win.downgrade();
        let side_win_weak = side_win.downgrade();
        let panel_win_weak = panel_win.downgrade();
        let latest_geo = latest_geo.clone();
        let win_margin_rc = win_margin_rc.clone();

        let drag_origin: Rc<RefCell<Option<(i32, i32)>>> = Rc::new(RefCell::new(None));
        let dragging: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));

        let drag_start_mon_geo: Rc<RefCell<Option<(i32, i32)>>> = Rc::new(RefCell::new(None));

        let ghost_drag_monitor: Rc<RefCell<Option<gdk::Monitor>>> = Rc::new(RefCell::new(None));

        let drag = GestureDrag::new();

        drag.connect_drag_begin({
            let latest_geo = latest_geo.clone();
            let win_margin_rc = win_margin_rc.clone();
            let drag_origin = drag_origin.clone();
            let dragging = dragging.clone();
            let btn_min_inner = btn_min.clone();
            let current_monitor_rc = current_monitor_rc.clone();
            let drag_start_mon_geo = drag_start_mon_geo.clone();
            let ghost_drag_monitor = ghost_drag_monitor.clone();
            move |_gesture, _x, _y| {
                let is_floating = latest_geo
                    .borrow()
                    .as_ref()
                    .map(|g| g.is_floating)
                    .unwrap_or(false);
                if !is_floating {
                    *drag_origin.borrow_mut() = None;
                    *drag_start_mon_geo.borrow_mut() = None;
                    *ghost_drag_monitor.borrow_mut() = None;
                    return;
                }
                *drag_origin.borrow_mut() = Some(*win_margin_rc.borrow());
                *dragging.borrow_mut() = false;

                *drag_start_mon_geo.borrow_mut() = current_monitor_rc.borrow().as_ref().map(|m| {
                    let g = m.geometry();
                    (g.x(), g.y())
                });
                *ghost_drag_monitor.borrow_mut() = current_monitor_rc.borrow().clone();

                if let Some(native) = btn_min_inner.native() {
                    if let Some(surface) = native.surface() {
                        surface.set_cursor(gdk::Cursor::from_name("none", None).as_ref());
                    }
                }
            }
        });

        drag.connect_drag_update({
            let win_weak = win_weak.clone();
            let side_win_weak = side_win_weak.clone();
            let ghost_win_weak = ghost_win_weak.clone();
            let panel_win_weak = panel_win_weak.clone();
            let panel_open = panel_open.clone();
            let latest_geo = latest_geo.clone();
            let drag_origin = drag_origin.clone();
            let dragging = dragging.clone();
            let drag_start_mon_geo = drag_start_mon_geo.clone();
            let ghost_drag_monitor = ghost_drag_monitor.clone();
            move |_gesture, dx, dy| {
                let Some((top0, left0)) = *drag_origin.borrow() else {
                    return;
                };
                let Some((mon_x0, mon_y0)) = *drag_start_mon_geo.borrow() else {
                    return;
                };
                let Some(win) = win_weak.upgrade() else {
                    return;
                };

                let dx = dx.round() as i32;
                let dy = dy.round() as i32;

                if !*dragging.borrow() {
                    if dx.abs() < DRAG_THRESHOLD as i32 && dy.abs() < DRAG_THRESHOLD as i32 {
                        return;
                    }
                    *dragging.borrow_mut() = true;

                    if let (Some(ghost_win), Some(geo)) =
                        (ghost_win_weak.upgrade(), latest_geo.borrow().clone())
                    {
                        if let Some(monitor) = ghost_drag_monitor.borrow().as_ref() {
                            ghost_win.set_monitor(Some(monitor));
                        }
                        ghost_box_set_size(&ghost_win, geo.xsize.max(1), geo.ysize.max(1));
                        ghost_box_set_icon(&ghost_win, geo.app_id.as_deref());
                        ghost_win.set_visible(true);
                    }
                }

                win.set_margin(Edge::Top, top0 + dy);
                win.set_margin(Edge::Left, left0 + dx);

                if panel_open.get() {
                    if let Some(panel) = panel_win_weak.upgrade() {
                        panel.set_margin(Edge::Top, top0 + dy + win.height());
                        panel.set_margin(Edge::Left, left0 + dx);
                    }
                }

                if let (Some(side), Some(geo)) =
                    (side_win_weak.upgrade(), latest_geo.borrow().as_ref())
                {
                    let (t, l) = side_btn_margins(geo);
                    side.set_margin(Edge::Top, t + dy);
                    side.set_margin(Edge::Left, l + dx);
                }

                if let (Some(ghost_win), Some(geo)) =
                    (ghost_win_weak.upgrade(), latest_geo.borrow().clone())
                {
                    let ghost_abs_top = mon_y0 + (geo.y - 4) + dy;
                    let ghost_abs_left = mon_x0 + (geo.x - 4) + dx;

                    let current_connector = ghost_drag_monitor
                        .borrow()
                        .as_ref()
                        .and_then(|m| m.connector())
                        .map(|c| c.to_string());
                    if let Some(target) = monitor_at_point(ghost_abs_left, ghost_abs_top) {
                        let target_connector = target.connector().map(|c| c.to_string());
                        if current_connector != target_connector {
                            ghost_win.set_visible(false);
                            ghost_win.set_monitor(Some(&target));
                            ghost_box_set_size(&ghost_win, geo.xsize.max(1), geo.ysize.max(1));
                            ghost_box_set_icon(&ghost_win, geo.app_id.as_deref());
                            ghost_win.set_visible(true);
                            *ghost_drag_monitor.borrow_mut() = Some(target);
                        }
                    }

                    if let Some(mon_geo) =
                        ghost_drag_monitor.borrow().as_ref().map(|m| m.geometry())
                    {
                        ghost_win.set_margin(Edge::Top, ghost_abs_top - mon_geo.y());
                        ghost_win.set_margin(Edge::Left, ghost_abs_left - mon_geo.x());
                    }
                }
            }
        });

        drag.connect_drag_end({
            let ghost_win_weak = ghost_win_weak.clone();
            let latest_geo = latest_geo.clone();
            let drag_origin = drag_origin.clone();
            let dragging = dragging.clone();
            let drag_start_mon_geo = drag_start_mon_geo.clone();
            let ghost_drag_monitor = ghost_drag_monitor.clone();
            let btn_min_done_inner = btn_min.clone();
            move |_gesture, dx, dy| {
                let was_dragging = *dragging.borrow();
                *dragging.borrow_mut() = false;

                let origin = *drag_origin.borrow();
                let start_mon_geo = *drag_start_mon_geo.borrow();
                let end_monitor = ghost_drag_monitor.borrow().clone();
                let geo = latest_geo.borrow().clone();

                *drag_origin.borrow_mut() = None;
                *drag_start_mon_geo.borrow_mut() = None;
                *ghost_drag_monitor.borrow_mut() = None;

                if let Some(ghost_win) = ghost_win_weak.upgrade() {
                    ghost_win.set_visible(false);
                }
                if let Some(native) = btn_min_done_inner.native() {
                    if let Some(surface) = native.surface() {
                        surface.set_cursor(gdk::Cursor::from_name("default", None).as_ref());
                    }
                }
                if let Some(win) = win_weak.upgrade() {
                    win.set_cursor_from_name(None);
                }

                if !was_dragging {
                    return;
                }

                let dx = dx.round() as i32;
                let dy = dy.round() as i32;
                if dx == 0 && dy == 0 {
                    return;
                }

                let crossed_output = match (&geo, &end_monitor) {
                    (Some(geo), Some(monitor)) => {
                        monitor.connector().as_deref() != Some(geo.output.as_str())
                    }
                    _ => false,
                };

                if crossed_output {
                    if let (Some((top0, left0)), Some((mon_x0, mon_y0)), Some(monitor)) =
                        (origin, start_mon_geo, end_monitor)
                    {
                        let abs_top = mon_y0 + top0 + dy;
                        let abs_left = mon_x0 + left0 + dx;
                        let mon_geo = monitor.geometry();

                        if let Some(output) = monitor.connector() {
                            cyri_action(Action::MoveWindowToMonitor {
                                id: None,
                                output: output.to_string(),
                            });
                        }
                        cyri_action(Action::MoveFloatingWindow {
                            id: None,
                            x: PositionChange::SetFixed((abs_left - mon_geo.x()) as f64),
                            y: PositionChange::SetFixed((abs_top - mon_geo.y()) as f64),
                        });
                    }
                } else {
                    cyri_action(Action::MoveFloatingWindow {
                        id: None,
                        x: PositionChange::AdjustFixed(dx as f64),
                        y: PositionChange::AdjustFixed(dy as f64),
                    });
                }
            }
        });

        btn_min.add_controller(drag);
    }

    {
        let ghost_win_weak = ghost_win.downgrade();
        let resize_start: Rc<RefCell<Option<FocusedGeo>>> = Rc::new(RefCell::new(None));
        let resizing: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
        let app_in = app.clone();

        side_btn.set_cursor_from_name(Some("se-resize"));

        let resize_drag = GestureDrag::new();

        resize_drag.connect_drag_begin({
            let latest_geo = latest_geo.clone();
            let resize_start = resize_start.clone();
            let resizing = resizing.clone();
            let side_btn_in = side_btn.clone();
            move |_gesture, _x, _y| {
                *resizing.borrow_mut() = false;
                *resize_start.borrow_mut() = latest_geo.borrow().clone();
                if let Some(native) = side_btn_in.native() {
                    if let Some(surface) = native.surface() {
                        surface.set_cursor(gdk::Cursor::from_name("none", None).as_ref());
                    }
                }
            }
        });

        resize_drag.connect_drag_update({
            let ghost_win_weak = ghost_win_weak.clone();
            let resize_start = resize_start.clone();
            let resizing = resizing.clone();
            let current_monitor_rc = current_monitor_rc.clone();
            move |_gesture, dx, dy| {
                let Some(geo) = resize_start.borrow().clone() else {
                    return;
                };
                let Some(ghost_win) = ghost_win_weak.upgrade() else {
                    return;
                };

                let dx = dx.round() as i32;
                let dy = dy.round() as i32;

                if !*resizing.borrow() {
                    if dx.abs() < DRAG_THRESHOLD as i32 && dy.abs() < DRAG_THRESHOLD as i32 {
                        return;
                    }
                    *resizing.borrow_mut() = true;

                    if let Some(monitor) = current_monitor_rc.borrow().as_ref() {
                        ghost_win.set_monitor(Some(monitor));
                    }
                    ghost_box_set_icon(&ghost_win, geo.app_id.as_deref());
                    ghost_win.set_margin(Edge::Top, (geo.y - 4).max(0));
                    ghost_win.set_margin(Edge::Left, (geo.x - 4).max(0));
                    ghost_win.set_visible(true);
                }

                let (w, h) = resized_dims(&geo, dx, dy);
                ghost_box_set_size(&ghost_win, w, h);
                ghost_win.set_margin(Edge::Top, (geo.y - 4 - (h - geo.ysize) / 2).max(0));
                ghost_win.set_margin(Edge::Left, (geo.x - 4 - (w - geo.xsize) / 2).max(0));

                if let Some(child) = ghost_win.child() {
                    if in_card_range(w, h) {
                        child.add_css_class("ssdDragGhostCard");
                    } else {
                        child.remove_css_class("ssdDragGhostCard");
                    }
                }
            }
        });

        resize_drag.connect_drag_end({
            let ghost_win_weak = ghost_win_weak.clone();
            let resize_start = resize_start.clone();
            let resizing = resizing.clone();
            move |_gesture, dx, dy| {
                let was_resizing = *resizing.borrow();
                *resizing.borrow_mut() = false;
                let geo = resize_start.borrow_mut().take();

                if let Some(ghost_win) = ghost_win_weak.upgrade() {
                    ghost_win.set_visible(false);
                    if let Some(child) = ghost_win.child() {
                        child.remove_css_class("ssdDragGhostCard");
                    }
                }

                if !was_resizing {
                    return;
                }
                let Some(geo) = geo else {
                    return;
                };

                let (w, h) = resized_dims(&geo, dx.round() as i32, dy.round() as i32);

                if in_card_range(w, h) {
                    card::spawn_card(
                        &app_in,
                        CardSpec {
                            window_id: geo.id,
                            app_id: geo.app_id.clone(),
                            output: geo.output.clone(),
                            prev_x: geo.x,
                            prev_y: geo.y,
                            prev_w: geo.xsize,
                            prev_h: geo.ysize,
                            card_w: w,
                            card_h: h,
                        },
                    );
                    return;
                }

                let dw = w - geo.xsize;
                let dh = h - geo.ysize;

                if dw != 0 {
                    cyri_action(Action::SetWindowWidth {
                        id: None,
                        change: SizeChange::AdjustFixed(dw),
                    });
                }
                if dh != 0 {
                    cyri_action(Action::SetWindowHeight {
                        id: None,
                        change: SizeChange::AdjustFixed(dh),
                    });
                }

                if dw != 0 || dh != 0 {
                    cyri_action(Action::MoveFloatingWindow {
                        id: None,
                        x: PositionChange::AdjustFixed(-(dw as f64) / 2.0),
                        y: PositionChange::AdjustFixed(-(dh as f64) / 2.0),
                    });
                }
            }
        });

        side_btn.add_controller(resize_drag);
    }

    let win_weak = win.downgrade();
    let ghost_win_weak = ghost_win.downgrade();
    let side_weak = side_win.downgrade();
    let panel_win_weak = panel_win.downgrade();
    let bar_for_poll = bar.clone();
    let sides_for_poll = sides.clone();
    let app_for_poll = app.clone();
    let current_monitor_for_poll = current_monitor_rc.clone();
    let mut current_output: Option<String> = None;
    let mut sides_output: Option<String> = None;
    let sides_dirty_for_poll = sides_dirty.clone();

    gtk4::glib::timeout_add_local(Duration::from_millis(16), move || {
        let Some(win) = win_weak.upgrade() else {
            eprintln!("window upgrade broken");
            return gtk4::glib::ControlFlow::Break;
        };

        let Some(side_win) = side_weak.upgrade() else {
            return gtk4::glib::ControlFlow::Break;
        };

        let rx = rx.borrow();
        let mut last: Option<SsdEvent> = None;
        loop {
            match rx.try_recv() {
                Ok(ev) => last = Some(ev),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return gtk4::glib::ControlFlow::Break;
                }
            }
        }

        if let Some(ev) = last {
            let ev = match ev {
                SsdEvent::Focused(g) if card::is_card(g.id) => SsdEvent::NoFocus,
                e => e,
            };

            match ev {
                SsdEvent::Focused(geo) => {
                    let focus_changed = latest_geo
                        .borrow()
                        .as_ref()
                        .map(|g| g.id != geo.id)
                        .unwrap_or(false);
                    if focus_changed && panel_open.replace(false) {
                        close_panel(
                            &float_panel,
                            &panel_win,
                            &btn_float,
                            &panel_open,
                            &panel_gen,
                        );
                    }
                    *latest_geo.borrow_mut() = Some(geo.clone());

                    if sides_output.as_deref() != Some(&geo.output) || panel_open.get() {
                        sides_output = Some(geo.output.clone());
                        rebuild_sides(
                            &sides_for_poll,
                            &geo.output,
                            &app_for_poll,
                            current_monitor_for_poll.borrow().clone(),
                        );
                    }

                    if current_output.as_deref() != Some(&geo.output) {
                        match find_monitor_by_connector(&geo.output) {
                            Some(monitor) => {
                                win.set_monitor(Some(&monitor));
                                if let Some(ghost_win) = ghost_win_weak.upgrade() {
                                    ghost_win.set_monitor(Some(&monitor));
                                }
                                side_win.set_monitor(Some(&monitor));
                                if let Some(panel_win) = panel_win_weak.upgrade() {
                                    panel_win.set_monitor(Some(&monitor));
                                }
                                *current_monitor_rc.borrow_mut() = Some(monitor);
                                current_output = Some(geo.output.clone());
                            }
                            None => {
                                eprintln!("[ssd] unknown output: {}", geo.output);
                            }
                        }
                    }
                    let (side_top, side_left) = side_btn_margins(&geo);
                    side_win.set_margin(Edge::Top, side_top);
                    side_win.set_margin(Edge::Left, side_left);

                    if geo.is_floating {
                        side_win.set_visible(true);
                        win.set_anchor(Edge::Right, false);
                        bar_for_poll.set_size_request(-1, -1);
                        win.set_margin(Edge::Top, geo.y + 4);
                        win.set_margin(Edge::Left, geo.x + 4);
                        *win_margin_rc.borrow_mut() = (geo.y, geo.x);
                        if timendate.parent().as_ref() == Some(bar.upcast_ref()) {
                            bar.remove(&timendate);
                        }
                        win.set_visible(true);
                    } else {
                        side_win.set_visible(false);
                        win.set_visible(false);
                        if timendate.parent().as_ref() != Some(bar.upcast_ref()) {
                            bar.append(&timendate);
                        }
                        win.set_anchor(Edge::Right, true);
                        bar_for_poll.set_size_request(-1, -1);
                        win.set_margin(Edge::Top, geo.y);
                        win.set_margin(Edge::Left, geo.x);
                        *win_margin_rc.borrow_mut() = (geo.y, geo.x);

                        match current_monitor_rc.borrow().as_ref() {
                            Some(_) => {
                                win.set_margin(Edge::Right, 0);
                            }
                            None => {
                                win.set_anchor(Edge::Right, false);
                                bar_for_poll.set_size_request(geo.xsize, -1);
                            }
                        }
                    }
                }
                SsdEvent::NoFocus => {
                    *latest_geo.borrow_mut() = None;
                    panel_open.set(false);
                    panel_gen.set(panel_gen.get().wrapping_add(1));
                    float_panel.remove_css_class("ssdFloatPanelOpen");
                    panel_win.set_visible(false);
                    btn_float.remove_css_class("ssdFloatActive");
                    win.set_visible(false);
                    side_win.set_visible(false);
                    if let Some(ghost_win) = ghost_win_weak.upgrade() {
                        ghost_win.set_visible(false);
                    }
                }
            }
        }

        if sides_dirty_for_poll.replace(false) {
            let geo = latest_geo.borrow().clone();
            if let Some(geo) = geo {
                sides_output = Some(geo.output.clone());
                rebuild_sides(
                    &sides_for_poll,
                    &geo.output,
                    &app_for_poll,
                    current_monitor_for_poll.borrow().clone(),
                );
            }
        }

        gtk4::glib::ControlFlow::Continue
    });
}

fn in_card_range(w: i32, h: i32) -> bool {
    w <= CARD_TRIGGER && h <= CARD_TRIGGER
}

fn resized_dims(geo: &FocusedGeo, dx: i32, dy: i32) -> (i32, i32) {
    (
        (geo.xsize + dx * 2).max(MIN_RESIZE.min(geo.xsize)),
        (geo.ysize + dy * 2).max(MIN_RESIZE.min(geo.ysize)),
    )
}

fn side_btn_margins(geo: &FocusedGeo) -> (i32, i32) {
    (
        (geo.y + geo.ysize - 15).max(0),
        (geo.x + geo.xsize - 15).max(0),
    )
}

fn ghost_box_set_size(ghost_win: &ApplicationWindow, width: i32, height: i32) {
    if let Some(child) = ghost_win.child() {
        child.set_size_request(width, height);
    }
    ghost_win.set_default_size(width, height);
}

fn ghost_box_set_icon(ghost_win: &ApplicationWindow, app_id: Option<&str>) {
    let Some(child) = ghost_win.child() else {
        return;
    };
    let Ok(gbox) = child.downcast::<GtkBox>() else {
        return;
    };

    while let Some(c) = gbox.first_child() {
        gbox.remove(&c);
    }

    let icon_name = app_id.unwrap_or("application-x-executable");
    let image = Image::from_icon_name(icon_name);
    image.set_pixel_size(56);
    image.set_halign(gtk4::Align::Center);
    image.set_valign(gtk4::Align::Center);
    image.set_hexpand(true);
    image.set_vexpand(true);
    image.set_css_classes(&["ssdDragGhostIcon"]);
    gbox.append(&image);
}

const ICON_DIR: &str = "/var/lib/cynager/icons";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MonDir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone)]
struct MonitorMove {
    output: String,
    dir: MonDir,
}

/// Enabled outputs and their logical rectangles, from cyri.
fn query_monitor_layout() -> Vec<(String, (i32, i32, u32, u32))> {
    let Ok(mut sock) = Socket::connect() else {
        return Vec::new();
    };
    let Ok(Ok(Response::Outputs(outputs))) = sock.send(Request::Outputs) else {
        return Vec::new();
    };
    outputs
        .iter()
        .filter_map(|(name, out)| {
            let l = out.logical.as_ref()?;
            Some((name.clone(), (l.x, l.y, l.width, l.height)))
        })
        .collect()
}

/// One nearest monitor per direction, relative to `current_output`.
fn monitor_moves(
    layout: &[(String, (i32, i32, u32, u32))],
    current_output: &str,
) -> Vec<MonitorMove> {
    let Some(cur) = layout
        .iter()
        .find(|(n, _)| n == current_output)
        .map(|(_, r)| *r)
    else {
        return Vec::new();
    };
    let (cx, cy, cw, ch) = (cur.0, cur.1, cur.2 as i32, cur.3 as i32);
    let cxc = cx + cw / 2;
    let cyc = cy + ch / 2;

    let mut best: Vec<Option<(u64, MonitorMove)>> = vec![None, None, None, None];

    for (name, (x, y, w, h)) in layout {
        if name == current_output {
            continue;
        }
        let (x, y, w, h) = (*x, *y, *w as i32, *h as i32);
        let overlap_y = y < cy + ch && y + h > cy;
        let overlap_x = x < cx + cw && x + w > cx;

        let dir = if overlap_y && x + w <= cx {
            MonDir::Left
        } else if overlap_y && x >= cx + cw {
            MonDir::Right
        } else if overlap_x && y + h <= cy {
            MonDir::Up
        } else if overlap_x && y >= cy + ch {
            MonDir::Down
        } else {
            let dx = (x + w / 2) - cxc;
            let dy = (y + h / 2) - cyc;
            if dx.abs() >= dy.abs() {
                if dx < 0 { MonDir::Left } else { MonDir::Right }
            } else if dy < 0 {
                MonDir::Up
            } else {
                MonDir::Down
            }
        };

        let dx = (x + w / 2 - cxc) as i64;
        let dy = (y + h / 2 - cyc) as i64;
        let dist = (dx * dx + dy * dy) as u64;
        let idx = match dir {
            MonDir::Left => 0,
            MonDir::Right => 1,
            MonDir::Up => 2,
            MonDir::Down => 3,
        };
        if best[idx].as_ref().is_none_or(|(d, _)| dist < *d) {
            best[idx] = Some((
                dist,
                MonitorMove {
                    output: name.clone(),
                    dir,
                },
            ));
        }
    }

    [0usize, 2, 3, 1]
        .into_iter()
        .filter_map(|i| best[i].take().map(|(_, m)| m))
        .collect()
}

fn dir_name(dir: MonDir) -> &'static str {
    match dir {
        MonDir::Left => "left",
        MonDir::Right => "right",
        MonDir::Up => "up",
        MonDir::Down => "down",
    }
}

fn monitor_move_btn(dir: MonDir, target: Option<&str>) -> Button {
    let icon_name = match dir {
        MonDir::Left => "caret-left",
        MonDir::Right => "caret-right",
        MonDir::Up => "caret-up",
        MonDir::Down => "caret-down",
    };
    let icon = Image::from_file(format!("{ICON_DIR}/{icon_name}-solid-full.svg"));
    icon.set_pixel_size(42);

    let b = make_btn("", &["winctrlpnlBtn"]);
    b.set_child(Some(&icon));
    b.set_size_request(26, 22);

    match target {
        Some(output) => {
            b.set_tooltip_text(Some(&format!("Move to {output}")));
            let output = output.to_string();
            b.connect_clicked(move |_| {
                cyri_action(Action::MoveWindowToMonitor {
                    id: None,
                    output: output.clone(),
                });
            });
        }
        None => {
            b.set_sensitive(false);
            b.set_opacity(0.25);
            b.set_tooltip_text(Some(&format!("No monitor to the {}", dir_name(dir))));
        }
    }
    b
}

/// (active index, lowest index, highest index) of the workspaces on `output`.
fn workspace_bounds(output: &str) -> Option<(u8, u8, u8)> {
    let mut sock = Socket::connect().ok()?;
    let Ok(Ok(Response::Workspaces(ws))) = sock.send(Request::Workspaces) else {
        return None;
    };
    let on_output: Vec<&Workspace> = ws
        .iter()
        .filter(|w| w.output.as_deref() == Some(output))
        .collect();
    let active = on_output.iter().find(|w| w.is_active)?.idx;
    let min = on_output.iter().map(|w| w.idx).min()?;
    let max = on_output.iter().map(|w| w.idx).max()?;
    Some((active, min, max))
}

fn workspace_move_btn(up: bool, enabled: bool) -> Button {
    let icon_name = if up { "caret-up" } else { "caret-down" };
    let icon = Image::from_file(format!("{ICON_DIR}/{icon_name}-solid-full.svg"));
    icon.set_pixel_size(42);

    let b = make_btn("", &["winctrlpnlBtn"]);
    b.set_child(Some(&icon));
    b.set_size_request(26, 22);

    if enabled {
        b.set_tooltip_text(Some(if up {
            "Move window to workspace above"
        } else {
            "Move window to workspace below"
        }));
        b.connect_clicked(move |_| {
            cyri_action(if up {
                Action::MoveWindowToWorkspaceUp { focus: true }
            } else {
                Action::MoveWindowToWorkspaceDown { focus: true }
            });
        });
    } else {
        b.set_sensitive(false);
        b.set_opacity(0.25);
        b.set_tooltip_text(Some(if up {
            "No workspace above"
        } else {
            "No workspace below"
        }));
    }
    b
}

fn rebuild_sides(
    sides: &GtkBox,
    current_output: &str,
    app: &gtk4::Application,
    monitor: Option<gdk::Monitor>,
) {
    while let Some(c) = sides.first_child() {
        sides.remove(&c);
    }

    let layout = query_monitor_layout();

    sides.set_orientation(Orientation::Horizontal);

    if layout.len() > 1 {
        let moves = monitor_moves(&layout, current_output);

        let grid = gtk4::Grid::new();
        grid.set_row_spacing(0);
        grid.set_column_spacing(0);
        grid.set_halign(gtk4::Align::Center);
        grid.set_valign(gtk4::Align::Center);

        for dir in [MonDir::Up, MonDir::Left, MonDir::Right, MonDir::Down] {
            let target = moves
                .iter()
                .find(|m| m.dir == dir)
                .map(|m| m.output.as_str());
            let b = monitor_move_btn(dir, target);
            match dir {
                MonDir::Up => grid.attach(&b, 1, 0, 1, 1),
                MonDir::Left => grid.attach(&b, 0, 1, 1, 1),
                MonDir::Right => grid.attach(&b, 2, 1, 1, 1),
                MonDir::Down => grid.attach(&b, 1, 2, 1, 1),
            }
        }

        sides.append(&grid);

        let sep = Separator::new(Orientation::Vertical);
        sep.set_opacity(0.3);
        sep.set_css_classes(&["ssdSidesSep"]);
        sides.append(&sep);
    }

    let bounds = workspace_bounds(current_output);
    let can_up = bounds.is_none_or(|(active, min, _)| active > min);

    let btn_save_layout = make_btn("", &["winctrlpnlBtn", "savectrlpnlbtn"]);
    let saveicon = Image::from_file(format!("/var/lib/cynager/icons/savesnap.svg"));
    saveicon.set_pixel_size(16);
    btn_save_layout.set_child(Some(&saveicon));
    btn_save_layout.set_hexpand(true);
    btn_save_layout.set_halign(gtk4::Align::Center);
    btn_save_layout.set_margin_top(10);
    btn_save_layout.set_tooltip_text(Some("Save desktop layout"));
    btn_save_layout.set_cursor_from_name(Some("pointer"));

    {
        let app = app.clone();
        let monitor = monitor.clone();
        btn_save_layout.connect_clicked(move |_| {
            crate::snapshot::open_save_dialog(&app, monitor.clone());
        });
    }

    let ws_box = GtkBox::new(Orientation::Vertical, 0);
    ws_box.set_css_classes(&["ssdWsUpDown"]);
    ws_box.set_valign(gtk4::Align::Center);
    ws_box.append(&workspace_move_btn(true, can_up));
    ws_box.append(&workspace_move_btn(false, true));
    ws_box.append(
        &Separator::builder()
            .orientation(Horizontal)
            .opacity(0.6)
            .build(),
    );
    ws_box.append(&btn_save_layout);
    sides.append(&ws_box);

    sides.set_visible(true);
}

pub(crate) fn monitor_at_point(x: i32, y: i32) -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    let monitors = display.monitors();
    for i in 0..monitors.n_items() {
        let monitor = monitors.item(i)?.downcast::<gdk::Monitor>().ok()?;
        let g = monitor.geometry();
        if x >= g.x() && x < g.x() + g.width() && y >= g.y() && y < g.y() + g.height() {
            return Some(monitor);
        }
    }
    None
}

pub(crate) fn find_monitor_by_connector(connector: &str) -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    let monitors = display.monitors();
    for i in 0..monitors.n_items() {
        let monitor = monitors.item(i)?.downcast::<gdk::Monitor>().ok()?;
        if monitor.connector().as_deref() == Some(connector) {
            return Some(monitor);
        }
    }
    None
}

fn make_btn(label: &str, classes: &[&str]) -> Button {
    let b = Button::with_label(label);
    b.set_css_classes(classes);
    b
}

pub(crate) fn cyri_action(action: Action) {
    if let Ok(mut sock) = Socket::connect() {
        let _ = sock.send(Request::Action(action));
    }
}

fn cyri_event_loop(tx: mpsc::Sender<SsdEvent>) {
    let (poke_tx, poke_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        while poke_rx.recv().is_ok() {
            while poke_rx.recv_timeout(Duration::from_millis(15)).is_ok() {}
            let msg = query_focused_geo().map_or(SsdEvent::NoFocus, SsdEvent::Focused);
            if tx.send(msg).is_err() {
                return;
            }
        }
    });

    loop {
        let Ok(mut sock) = Socket::connect() else {
            eprintln!("[ssd] failed to connect to cyri socket, retrying");
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };

        let Ok(Ok(Response::Handled)) = sock.send(Request::EventStream) else {
            eprintln!("[ssd] cyri rejected EventStream, retrying");
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };

        if poke_tx.send(()).is_err() {
            return;
        }

        let mut read_event = sock.read_events();
        loop {
            match read_event() {
                Ok(_) => {
                    if poke_tx.send(()).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    eprintln!("[ssd] event-stream error: {e}, reconnecting");
                    break;
                }
            }
        }

        std::thread::sleep(Duration::from_millis(300));
    }
}

fn query_focused_geo() -> Option<FocusedGeo> {
    let workspaces = {
        let mut sock = Socket::connect().ok()?;
        match sock.send(Request::Workspaces) {
            Ok(Ok(Response::Workspaces(ws))) => ws,
            _ => {
                eprintln!("[ssd] failed to query workspaces");
                return None;
            }
        }
    };

    let mut sock = Socket::connect().ok()?;
    let w = match sock.send(Request::FocusedWindow) {
        Ok(Ok(Response::FocusedWindow(Some(w)))) => w,
        Ok(Ok(Response::FocusedWindow(None))) => return None,
        other => {
            eprintln!("[ssd] unexpected FocusedWindow response: {:?}", other);
            return None;
        }
    };

    if forces_csd(w.app_id.as_deref()) {
        return None;
    }

    let is_floating = w.is_floating;

    let (x, y) = w
        .layout
        .tile_pos_in_workspace_view
        .unwrap_or_else(|| (0.0, 0.0));

    let (xsize, ysize) = w.layout.tile_size;

    let Some(output) = w
        .workspace_id
        .and_then(|wid| workspaces.iter().find(|ws| ws.id == wid))
        .and_then(|ws| ws.output.clone())
    else {
        return None;
    };

    Some(FocusedGeo {
        id: w.id,
        x: x.round() as i32,
        y: y.round() as i32,
        xsize: xsize.round() as i32,
        ysize: ysize.round() as i32,
        output,
        is_floating,
        app_id: w.app_id.clone(),
    })
}
